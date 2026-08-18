use std::path::Path;

use crate::crowd_entry::{
    calibration::{FinalProbabilityEstimateV1, ProbabilityCalibrationStatusV1},
    contract::{
        CandidateEligibilityV1, ContractBook, ContractBookUpdate, ContractCandidate,
        ContractCandidateBatch,
    },
    display::{
        CrowdEntryDisplayData, format_conflict_block, format_exit_line, format_ready_line,
        format_registered_block, format_reversal_block,
    },
    features::ZoneFeaturesV1,
    forecast::{ForecastDirection, ForecastDraft, ForecastId, ZoneBand, ZoneId, ZoneSource},
    monte_carlo::{MonteCarloEstimateV1, MonteCarloParameterSnapshotV1},
    path_display_state::CrowdPathDisplayEvent,
    path_monte_carlo::{CrowdPathCounts, CrowdPathOutcome},
    probability::CrowdProbabilitiesV1,
    settlement::{
        CrowdEntryMonteCarloSettlementPayload, CrowdEntryMonteCarloSettlementResult,
        contract_task_draft, resolve_crowd_entry_contract_payload,
        resolve_crowd_entry_monte_carlo_payload,
    },
};
use crate::liquidity::domain::types::DepthPressure;
use crate::settlement::SettlementEvidence;

fn draft(direction: ForecastDirection) -> ForecastDraft {
    let zone = ZoneBand::normalized(100_000.0, 5.0).unwrap();
    let zone_id = ZoneId::new(1_650_000, zone, ZoneSource::RangeHigh).unwrap();
    ForecastDraft {
        forecast_id: ForecastId::new(&zone_id, direction),
        zone_id,
        zone,
        sources: vec![
            ZoneSource::RangeHigh,
            ZoneSource::VolumeValueHigh,
            ZoneSource::HighVolumeNode,
        ],
        direction,
        crowd_probabilities: match direction {
            ForecastDirection::Long => CrowdProbabilitiesV1::new(0.7, 0.2, 0.1).unwrap(),
            ForecastDirection::Short => CrowdProbabilitiesV1::new(0.2, 0.7, 0.1).unwrap(),
        },
        signal_ts_ms: 1_650_000,
        window_start_ms: 1_650_000,
        target_ts_ms: 2_250_000,
        entry_price: 100_000.0,
    }
}

fn features() -> ZoneFeaturesV1 {
    ZoneFeaturesV1 {
        observed_at_ms: 1_650_000,
        snapshot_age_ms: 20,
        max_snapshot_age_ms: 2_000,
        remaining_window_ms: 150_000,
        current_price: 100_000.0,
        zone_distance_bps: -1.6,
        inside_zone: true,
        trade_flow_available: true,
        aggressive_buy_acceleration: Some(2.0),
        aggressive_sell_acceleration: Some(0.73),
        cvd_delta_60s: Some(30.0),
        price_change_60s_bps: Some(3.2),
        oi_change_pct: Some(0.2),
        oi_age_ms: Some(4_200),
        oi_is_stale: false,
        bid_change_pct_30s: Some(6.3),
        ask_change_pct_30s: Some(-12.0),
        depth_pressure: DepthPressure::BuyStrengthening,
    }
}

fn registered_contract() -> crate::crowd_entry::contract::RegisteredContract {
    let primary_draft = draft(ForecastDirection::Long);
    let primary = ContractCandidate {
        draft: primary_draft,
        eligibility: CandidateEligibilityV1 {
            blockers: Vec::new(),
            registration_eligible: true,
        },
        features: features(),
    };
    let mut resonance = primary.clone();
    resonance.draft.zone = ZoneBand::normalized(100_200.0, 5.0).unwrap();
    resonance.draft.zone_id =
        ZoneId::new(1_650_000, resonance.draft.zone, ZoneSource::VolumePoc).unwrap();
    resonance.draft.forecast_id =
        ForecastId::new(&resonance.draft.zone_id, ForecastDirection::Long);
    resonance.draft.sources = vec![ZoneSource::VolumePoc];
    resonance.features.zone_distance_bps = -20.0;
    let mut book = ContractBook::default();
    let updates = book
        .observe_batch_with_monte_carlo(
            ContractCandidateBatch::new(vec![resonance, primary]).unwrap(),
            |_| {
                let mut estimate = MonteCarloEstimateV1::ready(
                    77,
                    20_000,
                    100_000.0,
                    100_000.0,
                    0.70,
                    0.20,
                    0.10,
                    0.63,
                    0.37,
                    0.60,
                    0.66,
                    MonteCarloParameterSnapshotV1::default(),
                )?;
                estimate.p_follow_given_long = Some(0.42);
                estimate.p_fade_given_long = Some(0.58);
                estimate.p_follow_given_short = Some(0.55);
                estimate.p_fade_given_short = Some(0.45);
                let mut counts = CrowdPathCounts::default();
                for _ in 0..272 {
                    counts.record(CrowdPathOutcome::Follow, true, true, false);
                }
                for _ in 0..82 {
                    counts.record(CrowdPathOutcome::AbsorbReverse, true, true, false);
                }
                for _ in 0..245 {
                    counts.record(CrowdPathOutcome::SweepReverse, true, true, true);
                }
                for _ in 0..81 {
                    counts.record(CrowdPathOutcome::DirectOpposite, true, true, false);
                }
                for _ in 0..140 {
                    counts.record(CrowdPathOutcome::Unresolved, true, false, false);
                }
                for _ in 0..180 {
                    counts.record(CrowdPathOutcome::Unresolved, false, false, false);
                }
                estimate.crowd_path = Some(counts.into_estimate(
                    ForecastDirection::Long,
                    ZoneBand::normalized(100_000.0, 5.0).unwrap(),
                    ZoneBand::normalized(99_800.0, 5.0).unwrap(),
                )?);
                Ok(estimate)
            },
        )
        .unwrap();
    let ContractBookUpdate::Registered(contract) = updates.into_iter().next().unwrap() else {
        panic!("expected registration");
    };
    *contract
}

#[test]
fn operational_events_are_concise_chinese_lines() {
    assert_eq!(
        format_ready_line("BTCUSDT", Path::new("logs/crowd_entry_forecast")),
        "[就绪] Crowd Entry · BTCUSDT · 十分钟研究 · 输出 logs/crowd_entry_forecast"
    );
    assert_eq!(format_exit_line(), "[退出] Crowd Entry 已停止");
    assert_eq!(
        super::format_monte_carlo_warmup_line(&super::MonteCarloWarmupDisplayV1 {
            trade_count: 14,
            required_trade_count: 20,
            residual_count: 13,
            required_residual_count: 19,
            aggressive_buy_count: 8,
            aggressive_sell_count: 6,
            history_span_ms: 7_400,
            execution_grade: true,
        }),
        "[预热] 成交 14/20 · 残差 13/19 · 主动买 8 · 主动卖 6 · 历史 7.4s · 盘口完整"
    );
}

#[test]
fn pending_probability_line_is_a_compact_monte_carlo_heartbeat() {
    let line = super::format_monte_carlo_heartbeat_line(&super::MonteCarloHeartbeatDisplayV1 {
        p_up: Some(0.507),
        p_down: Some(0.493),
        status: super::MonteCarloHeartbeatStatusV1::Observing,
    });

    assert_eq!(line, "[保活] MC UP 50.7% / DOWN 49.3% · 状态=观察中");
}

#[test]
fn frozen_probability_heartbeat_marks_awaiting_settlement() {
    let line = super::format_monte_carlo_heartbeat_line(&super::MonteCarloHeartbeatDisplayV1 {
        p_up: Some(0.34),
        p_down: Some(0.66),
        status: super::MonteCarloHeartbeatStatusV1::FrozenAwaitingSettlement,
    });

    assert_eq!(line, "[保活] MC UP 34.0% / DOWN 66.0% · 状态=冻结待结算");
}

#[test]
fn not_ready_heartbeat_does_not_invent_probabilities() {
    let line = super::format_monte_carlo_heartbeat_line(&super::MonteCarloHeartbeatDisplayV1 {
        p_up: None,
        p_down: None,
        status: super::MonteCarloHeartbeatStatusV1::WarmingUp,
    });

    assert_eq!(line, "[保活] MC 未就绪 · 状态=数据预热中");
}

#[test]
fn pending_probability_heartbeat_keeps_up_down_order() {
    let line = super::format_monte_carlo_heartbeat_line(&super::MonteCarloHeartbeatDisplayV1 {
        p_up: Some(0.458),
        p_down: Some(0.542),
        status: super::MonteCarloHeartbeatStatusV1::Observing,
    });

    assert_eq!(line, "[保活] MC UP 45.8% / DOWN 54.2% · 状态=观察中");
}

#[test]
fn registration_block_explains_crowd_side_and_raw_evidence() {
    let draft = draft(ForecastDirection::Long);
    let features = features();
    let advice = registered_contract().advice;
    let block = format_registered_block(CrowdEntryDisplayData {
        draft: &draft,
        features: &features,
        advice: Some(&advice),
        observed_at_ms: 1_650_000,
    });

    assert!(block.contains("疑似散户多单开仓区"));
    assert!(block.contains("多70.0% / 空20.0%"));
    assert!(block.contains("买方加速 2.00x"));
    assert!(block.contains("60秒CVD +30.00 BTC"));
    assert!(block.contains("OI         +0.200%"));
    assert!(block.contains("卖盘变化 -12.0%"));
    assert!(block.contains("区间高点"));
    assert!(block.contains("买方加速"));
    assert!(block.contains("固定十分钟"));
    assert!(block.contains("后续只记录路径"));
    assert!(block.contains("研究建议   UP · 跟随散户买方订单流"));
    assert!(block.contains(&format!(
        "结构概率   UP {:.1}% / DOWN {:.1}%",
        advice.structural_up_probability * 100.0,
        advice.structural_down_probability * 100.0,
    )));
    assert!(block.contains("当前区域结构测算 · 未经过历史校准"));
    assert!(block.contains("蒙特卡洛概率"));
    assert!(block.contains("建议与结构概率冻结"));
}

#[test]
fn short_reversal_and_conflict_are_explicit_data_blocks() {
    let mut draft = draft(ForecastDirection::Short);
    draft.crowd_probabilities = CrowdProbabilitiesV1::new(0.25, 0.65, 0.10).unwrap();
    let features = features();
    let data = CrowdEntryDisplayData {
        draft: &draft,
        features: &features,
        advice: None,
        observed_at_ms: 1_650_000,
    };
    let reversal = format_reversal_block(data, ForecastDirection::Long);

    assert!(reversal.contains("首次反向证据"));
    assert!(reversal.contains("冻结方向   疑似散户多单开仓"));
    assert!(reversal.contains("当前概率   激进卖方开仓意图更强"));
    assert!(reversal.contains("不重复登记"));
    assert!(reversal.contains("建议与结构概率保持首次冻结"));
    assert!(!reversal.contains("研究建议"));

    draft.crowd_probabilities = CrowdProbabilitiesV1::new(0.45, 0.45, 0.10).unwrap();
    let conflict = format_conflict_block(CrowdEntryDisplayData {
        draft: &draft,
        features: &features,
        advice: None,
        observed_at_ms: 1_650_000,
    });
    assert!(conflict.contains("多空证据冲突"));
    assert!(conflict.contains("多45.0% / 空45.0%"));
    assert!(conflict.contains("方向不明 · 不登记"));
    assert!(!conflict.contains("direction="));
}

#[test]
fn unavailable_and_stale_oi_are_not_formatted_as_zero() {
    let draft = draft(ForecastDirection::Long);
    let mut missing = features();
    missing.oi_change_pct = None;
    missing.oi_age_ms = None;
    let missing_block = format_registered_block(CrowdEntryDisplayData {
        draft: &draft,
        features: &missing,
        advice: None,
        observed_at_ms: 1_650_000,
    });
    assert!(missing_block.contains("OI         不可用"));

    missing.oi_is_stale = true;
    missing.oi_age_ms = Some(130_000);
    let stale_block = format_registered_block(CrowdEntryDisplayData {
        draft: &draft,
        features: &missing,
        advice: None,
        observed_at_ms: 1_650_000,
    });
    assert!(stale_block.contains("OI         已过期 · 数据年龄 130.0s"));
}

#[test]
fn monte_carlo_contract_card_is_one_quiet_path_decision_snapshot() {
    let contract = registered_contract();
    let diagnostics = crate::crowd_entry::trade_reservoir::TradeReservoirDiagnosticsV1 {
        retained_trade_count: 24,
        residual_count: 23,
        aggressive_buy_count: 13,
        aggressive_sell_count: 11,
        history_span_ms: 18_400,
        ..Default::default()
    };

    let card = super::format_contract_card_with_input(
        "BTCUSDT",
        &contract,
        1_650_000,
        0.57,
        Some(&diagnostics),
    );

    assert!(card.contains("[首次冻结] BTCUSDT"));
    assert!(card.contains("疑似散户 LONG"));
    assert!(card.contains("主开仓区"));
    assert!(card.contains("预计不利区"));
    assert!(card.contains("当前价格"));
    assert!(card.contains("无条件概率（从当前状态出发）"));
    assert!(card.contains("触达主区       82.0%"));
    assert!(card.contains("触达并激活LONG 68.0%"));
    assert!(card.contains("完整路径概率（分母：全部有效模拟路径）"));
    assert!(card.contains("终局关系       顺势27.2% · 反向40.8% · 未决32.0%"));
    assert!(card.contains("条件路径概率（仅作机制解释，不改变模型方向）"));
    assert!(card.contains("顺势40.0% · 反向60.0%"));
    assert!(card.contains("顺势路径       直接100.0%"));
    assert!(card.contains("反向路径       直接19.9% · 吸收20.1% · 扫后收回60.0%"));
    assert!(card.contains("反向扫后收回   总体24.5% · 占反向路径60.0%"));
    assert!(card.contains("模型方向       UP（看涨）63.0%"));
    assert!(card.contains("方向依据       十分钟固定结算：UP 63.0% / DOWN 37.0%"));
    assert!(card.contains("路径解释       反向终局占优 · 扫流动性为主要机制"));
    assert!(!card.contains("人工建议"));
    assert!(!card.contains("判断依据"));
    assert!(card.contains("散户激活分布   做多70.0% / 做空20.0% / 未激活10.0% · 非结算概率"));
    assert!(card.contains("输入样本       成交24 · 买13/卖11 · 历史18.4s"));
    assert!(card.contains("★ 蒙特卡洛结算概率（十分钟固定结算）"));
    assert!(card.contains("主方向           UP（看涨）63.0%"));
    assert!(card.contains("对手方向         DOWN（看跌）37.0%"));
    assert!(card.contains("主方向置信区间   UP 60.0%–66.0%"));
    assert!(card.contains("概率状态         研究概率 · 未校准 · 非实盘指令"));
    assert!(!card.contains("散户方向概率"));
    assert!(card.contains("模拟说明       蒙特卡洛 20000 路径 · 有效20000 · seed=77 · 未校准"));
    assert!(!card.contains("原始触发证据"));
    assert!(!card.contains("原始打分"));
    assert!(card.contains("│ 触发基准       价格 100000.00"));
    assert!(card.contains("│ 观察周期       触发后完整十分钟"));
    assert!(card.contains(&format!(
        "│ 固定结算       {} · T0+600秒",
        super::local_time(contract.target_ts_ms)
    )));
    assert!(!card.contains("本轮开盘"));
    assert!(!card.contains("十分钟边界"));
    assert!(!card.contains("│ 散户激活   "));
    assert!(!card.contains("开仓方向"));
    assert_eq!(card.matches("┌─").count(), 1);
}

#[test]
fn monte_carlo_card_marks_down_as_bearish_dominant_side() {
    let mut contract = registered_contract();
    let estimate = contract.monte_carlo.as_mut().expect("monte carlo");
    estimate.p_up = Some(0.41);
    estimate.p_down = Some(0.59);
    estimate.p_up_ci_low = Some(0.371);
    estimate.p_up_ci_high = Some(0.439);

    let card = super::format_contract_card("BTCUSDT", &contract, 1_650_000, 0.57);

    assert!(card.contains("主方向           DOWN（看跌）59.0%"));
    assert!(card.contains("对手方向         UP（看涨）41.0%"));
    assert!(card.contains("主方向置信区间   DOWN 56.1%–62.9%"));
    assert!(card.contains("概率状态         研究概率 · 未校准 · 非实盘指令"));
}

#[test]
fn crowd_direction_probability_requires_one_valid_normalized_triple() {
    let mut estimate = MonteCarloEstimateV1::ready(
        77,
        20_000,
        99_900.0,
        100_000.0,
        0.2194,
        0.3964,
        0.3842,
        0.63,
        0.37,
        0.60,
        0.66,
        MonteCarloParameterSnapshotV1::default(),
    )
    .unwrap();
    assert_eq!(
        super::crowd_direction_probability_line(&estimate).as_deref(),
        Some("│ 散户激活分布   做多21.9% / 做空39.6% / 未激活38.4% · 非结算概率")
    );

    estimate.p_crowd_long = None;
    assert!(super::crowd_direction_probability_line(&estimate).is_none());
    estimate.p_crowd_long = Some(f64::NAN);
    assert!(super::crowd_direction_probability_line(&estimate).is_none());
    estimate.p_crowd_long = Some(1.1);
    assert!(super::crowd_direction_probability_line(&estimate).is_none());
    estimate.p_crowd_long = Some(0.2);
    estimate.p_crowd_short = Some(0.2);
    estimate.p_inactive = Some(0.2);
    assert!(super::crowd_direction_probability_line(&estimate).is_none());
}

#[test]
fn path_event_lines_show_concrete_price_zone_and_flow_data() {
    let entry = ZoneBand::normalized(100_000.0, 5.0).unwrap();
    let adverse = ZoneBand::normalized(99_800.0, 5.0).unwrap();
    let touch = super::format_crowd_path_event(&CrowdPathDisplayEvent::EntryZoneTouched {
        observed_at_ms: 1_650_000,
        price: 100_010.0,
        zone: entry,
        buy_qty_10s: Some(42.1),
        sell_qty_10s: Some(18.6),
    });
    let activation =
        super::format_crowd_path_event(&CrowdPathDisplayEvent::PrimaryDirectionActivated {
            observed_at_ms: 1_651_000,
            price: 100_012.0,
            direction: ForecastDirection::Long,
            net_qty: 23.5,
            flow_share: 0.387,
        });
    let adverse_touch =
        super::format_crowd_path_event(&CrowdPathDisplayEvent::AdverseZoneTouched {
            observed_at_ms: 1_652_000,
            price: 99_805.0,
            zone: adverse,
        });
    let reclaim = super::format_crowd_path_event(&CrowdPathDisplayEvent::EntryZoneReclaimed {
        observed_at_ms: 1_653_000,
        price: 99_960.0,
        zone: entry,
    });

    assert!(touch.contains("[触达主区]"));
    assert!(touch.contains("价格100010.00"));
    assert!(touch.contains("近10秒主动买42.10/主动卖18.60 BTC"));
    assert!(touch.contains(&format!("{:.2}–{:.2}", entry.lower, entry.upper)));
    assert!(activation.contains("[方向激活] LONG"));
    assert!(activation.contains("净主动量+23.50 BTC"));
    assert!(activation.contains("占比38.7%"));
    assert!(adverse_touch.contains("[触达不利区]"));
    assert!(adverse_touch.contains(&format!("{:.2}–{:.2}", adverse.lower, adverse.upper)));
    assert!(reclaim.contains("[收回主区]"));
    assert!(reclaim.contains("价格99960.00"));
    assert!(!touch.contains('\n'));
    assert!(!activation.contains('\n'));
}

#[test]
fn zero_touch_flow_is_described_instead_of_printed_as_fake_quantity() {
    let touch = super::format_crowd_path_event(&CrowdPathDisplayEvent::EntryZoneTouched {
        observed_at_ms: 1_650_000,
        price: 100_010.0,
        zone: ZoneBand::normalized(100_000.0, 5.0).unwrap(),
        buy_qty_10s: Some(0.0),
        sell_qty_10s: Some(0.0),
    });

    assert!(touch.contains("近10秒无主动成交"));
    assert!(!touch.contains("买0.00/卖0.00 BTC"));
}

#[test]
fn unavailable_touch_flow_is_not_presented_as_zero() {
    let touch = super::format_crowd_path_event(&CrowdPathDisplayEvent::EntryZoneTouched {
        observed_at_ms: 1_650_000,
        price: 100_010.0,
        zone: ZoneBand::normalized(100_000.0, 5.0).unwrap(),
        buy_qty_10s: None,
        sell_qty_10s: None,
    });

    assert!(touch.contains("近10秒主动成交数据暂不可用"));
    assert!(!touch.contains("0.00/"));
}

#[test]
fn not_ready_contract_card_lists_data_blockers_without_fake_probability() {
    let mut contract = registered_contract();
    contract.monte_carlo = Some(
        MonteCarloEstimateV1::not_ready(
            77,
            20_000,
            99_900.0,
            100_000.0,
            vec![
                "insufficient_recent_trades".to_owned(),
                "invalid_bid_depth".to_owned(),
            ],
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap(),
    );

    let card = super::format_contract_card("BTCUSDT", &contract, 1_650_000, 0.57);

    assert!(card.contains("蒙特卡洛未就绪"));
    assert!(card.contains("近期逐笔成交不足"));
    assert!(card.contains("买盘深度不可用"));
    assert!(card.contains("决策建议   OBSERVE · 不生成占位概率"));
    assert!(!card.contains("合约概率   UP"));
    assert!(!card.contains("50.0% / DOWN 50.0%"));
    assert!(!card.contains("结构概率"));
}

#[test]
fn v2_conflict_and_settlement_are_single_information_dense_lines() {
    let mut contract = registered_contract();
    contract.signal_ts_ms = 1_600_000;
    contract.window_start_ms = 1_200_000;
    contract.target_ts_ms = 1_800_000;
    let mut opposite = contract.primary.clone();
    opposite.draft.direction = ForecastDirection::Short;
    opposite.draft.crowd_probabilities = CrowdProbabilitiesV1::new(0.1, 0.8, 0.1).unwrap();
    let conflict = super::format_contract_conflict_line(&contract, &opposite, 0.57);
    assert!(conflict.contains("[路径冲突]"));
    assert!(conflict.contains("空方概率 多10.0%/空80.0%"));
    assert!(conflict.contains("原建议 UP"));
    assert!(!conflict.contains('\n'));

    let task = contract_task_draft(&contract, 5_000).unwrap();
    let payload = serde_json::from_value(task.payload_json).unwrap();
    let result = resolve_crowd_entry_contract_payload(
        &payload,
        &SettlementEvidence {
            settlement_id: task.settlement_id,
            aggregate_trade_id: 7,
            source: "binance_agg_trade".to_owned(),
            target_ts_ms: 1_800_000,
            actual_ts_ms: 1_800_001,
            price: 99_900.0,
            lag_ms: 1,
            timely: true,
            aggressive_buy: Some(false),
            high_price: Some(100_020.0),
            high_ts_ms: Some(1_700_000),
            low_price: Some(99_850.0),
            low_ts_ms: Some(1_750_000),
        },
    )
    .unwrap();
    let settlement = super::format_contract_settlement_line(&result);
    assert!(settlement.contains("[结算]"));
    assert!(settlement.contains("建议 UP"));
    assert!(settlement.contains("实际 DOWN"));
    assert!(settlement.contains("错误 -1R"));
    assert!(settlement.contains("概率误差"));
    assert!(!settlement.contains('\n'));
}

fn monte_carlo_settlement_result(
    settlement_price: f64,
    timely: bool,
) -> CrowdEntryMonteCarloSettlementResult {
    let estimate = MonteCarloEstimateV1::ready(
        77,
        20_000,
        100.0,
        100.0,
        0.70,
        0.20,
        0.10,
        0.57,
        0.43,
        0.54,
        0.61,
        MonteCarloParameterSnapshotV1::default(),
    )
    .unwrap();
    let payload = CrowdEntryMonteCarloSettlementPayload {
        horizon_protocol: crate::crowd_entry::horizon::SIGNAL_RELATIVE_HORIZON_PROTOCOL.to_owned(),
        contract_id: "crowd-entry-signal-10m:v1:1600000:2200000".to_owned(),
        forecast_id: "crowd-entry-contract-v3:1600000:2200000".to_owned(),
        signal_ts_ms: 1_600_000,
        window_start_ms: 1_600_000,
        target_ts_ms: 2_200_000,
        window_open_price: 100.0,
        signal_price: 100.0,
        monte_carlo: estimate,
        final_probability: Some(FinalProbabilityEstimateV1 {
            raw_up: 0.57,
            final_up: 0.3051,
            final_down: 0.6949,
            status: ProbabilityCalibrationStatusV1::EmpiricallyCalibrated,
            simulation_version: crate::crowd_entry::monte_carlo::MONTE_CARLO_VERSION.to_owned(),
            calibration_version: Some("crowd_entry_probability_calibration.v1".to_owned()),
            eligible_settlement_count: 80,
        }),
    };
    let settlement_id = crate::settlement::SettlementId::new(
        crate::config::SettlementLane::CrowdEntryForecast,
        &payload.contract_id,
    )
    .unwrap();
    resolve_crowd_entry_monte_carlo_payload(
        &payload,
        &SettlementEvidence {
            settlement_id,
            aggregate_trade_id: 7,
            source: "binance_agg_trade".to_owned(),
            target_ts_ms: 2_200_000,
            actual_ts_ms: 2_200_001,
            price: settlement_price,
            lag_ms: 1,
            timely,
            aggressive_buy: Some(true),
            high_price: Some(103.0),
            high_ts_ms: Some(1_700_000),
            low_price: Some(99.0),
            low_ts_ms: Some(1_650_000),
        },
    )
    .unwrap()
}

#[test]
fn restored_freeze_card_explains_recovered_pending_signal() {
    let estimate = MonteCarloEstimateV1::ready(
        77,
        20_000,
        64_787.20,
        64_787.20,
        0.0,
        1.0,
        0.0,
        0.578,
        0.422,
        0.55,
        0.61,
        MonteCarloParameterSnapshotV1::default(),
    )
    .unwrap();
    let payload = CrowdEntryMonteCarloSettlementPayload {
        horizon_protocol: crate::crowd_entry::horizon::SIGNAL_RELATIVE_HORIZON_PROTOCOL.to_owned(),
        contract_id: "crowd-entry-signal-10m:v1:1420000:2020000".to_owned(),
        forecast_id: "crowd-entry-contract-v3:1420000:2020000".to_owned(),
        signal_ts_ms: 1_420_000,
        window_start_ms: 1_420_000,
        target_ts_ms: 2_020_000,
        window_open_price: 64_787.20,
        signal_price: 64_787.20,
        monte_carlo: estimate,
        final_probability: Some(FinalProbabilityEstimateV1 {
            raw_up: 0.578,
            final_up: 0.578,
            final_down: 0.422,
            status: ProbabilityCalibrationStatusV1::Structural,
            simulation_version: crate::crowd_entry::monte_carlo::MONTE_CARLO_VERSION.to_owned(),
            calibration_version: None,
            eligible_settlement_count: 8,
        }),
    };

    let card = super::format_restored_freeze_card("BTCUSDT", &payload, 1_600_000)
        .expect("unexpired restored payload should be displayed");

    assert!(card.contains("[恢复冻结] BTCUSDT"), "{card}");
    assert!(
        card.contains("冻结预测       UP 57.8% / DOWN 42.2%"),
        "{card}"
    );
    assert!(card.contains("当前主方向     UP 57.8%"), "{card}");
    assert!(
        card.contains("概率状态       结构概率 · 尚未经验校准"),
        "{card}"
    );
    assert!(card.contains("有效结算       8 · 当前不足以校准"), "{card}");
    assert!(card.contains("触发价格       64787.20"), "{card}");
    assert!(card.contains("剩余420秒"), "{card}");
    assert!(
        card.contains("恢复原因       程序重启 · 延续原冻结信号 · 不重新计算"),
        "{card}"
    );
}

#[test]
fn monte_carlo_settlement_card_makes_a_down_hit_auditable() {
    let result = monte_carlo_settlement_result(99.0, true);

    let card = super::format_monte_carlo_settlement_line(&result);

    assert!(card.contains("[结算：命中]"), "{card}");
    assert!(card.contains("预测 DOWN 69.5% · 实际 DOWN"), "{card}");
    assert!(
        card.contains("价格 100.00 → 结算价 99.00（-1.00 / -100.00 bps）"),
        "{card}"
    );
    assert!(card.contains("概率评分 Brier 0.0931（越低越好）"), "{card}");
    assert_eq!(card.lines().count(), 4, "{card}");
    assert!(!card.contains("最终 UP"), "{card}");
    assert!(!card.contains("概率误差"), "{card}");
}

#[test]
fn monte_carlo_settlement_card_marks_a_wrong_direction_as_failed() {
    let result = monte_carlo_settlement_result(101.0, true);

    let card = super::format_monte_carlo_settlement_line(&result);

    assert!(card.contains("[结算：失败]"), "{card}");
    assert!(card.contains("预测 DOWN 69.5% · 实际 UP"), "{card}");
}

#[test]
fn monte_carlo_settlement_card_labels_non_evaluable_results() {
    let mut flat = monte_carlo_settlement_result(100.0, true);
    flat.event_direction = Some("flat".to_owned());
    flat.up_probability_squared_error = None;
    let flat_card = super::format_monte_carlo_settlement_line(&flat);
    assert!(flat_card.contains("[结算：持平 · 不计输赢]"), "{flat_card}");

    let mut missing_probability = monte_carlo_settlement_result(99.0, true);
    missing_probability.final_probability = None;
    missing_probability.monte_carlo.p_up = None;
    missing_probability.monte_carlo.p_down = None;
    missing_probability.up_probability_squared_error = None;
    let missing_card = super::format_monte_carlo_settlement_line(&missing_probability);
    assert!(missing_card.contains("[结算：不可评价]"), "{missing_card}");
    assert!(
        missing_card.contains("预测 不可用 · 实际 DOWN"),
        "{missing_card}"
    );

    let late = monte_carlo_settlement_result(99.0, false);
    let late_line = super::format_monte_carlo_settlement_line(&late);
    assert!(late_line.contains("样本无效，不计概率"), "{late_line}");
}

#[test]
fn crowd_path_settlement_card_reports_directional_failure_without_path_research() {
    let mut estimate = MonteCarloEstimateV1::ready(
        77,
        20_000,
        64_941.80,
        64_941.80,
        0.0,
        1.0,
        0.0,
        0.4264,
        0.5736,
        0.392,
        0.444,
        MonteCarloParameterSnapshotV1::default(),
    )
    .unwrap();
    let mut counts = CrowdPathCounts::default();
    for _ in 0..6 {
        counts.record(CrowdPathOutcome::SweepReverse, true, true, true);
    }
    for _ in 0..2 {
        counts.record(CrowdPathOutcome::Follow, true, true, false);
    }
    counts.record(CrowdPathOutcome::AbsorbReverse, true, true, false);
    counts.record(CrowdPathOutcome::DirectOpposite, true, true, false);
    estimate.crowd_path = Some(
        counts
            .into_estimate(
                ForecastDirection::Short,
                ZoneBand::normalized(64_955.0, 10.0).unwrap(),
                ZoneBand::normalized(65_020.0, 10.0).unwrap(),
            )
            .unwrap(),
    );
    let payload = CrowdEntryMonteCarloSettlementPayload {
        horizon_protocol: crate::crowd_entry::horizon::SIGNAL_RELATIVE_HORIZON_PROTOCOL.to_owned(),
        contract_id: "crowd-entry-signal-10m:v1:1600000:2200000".to_owned(),
        forecast_id: "crowd-entry-contract-v3:1600000:2200000".to_owned(),
        signal_ts_ms: 1_600_000,
        window_start_ms: 1_600_000,
        target_ts_ms: 2_200_000,
        window_open_price: 64_941.80,
        signal_price: 64_941.80,
        monte_carlo: estimate,
        final_probability: None,
    };
    let result = resolve_crowd_entry_monte_carlo_payload(
        &payload,
        &SettlementEvidence {
            settlement_id: crate::settlement::SettlementId::new(
                crate::config::SettlementLane::CrowdEntryForecast,
                &payload.contract_id,
            )
            .unwrap(),
            aggregate_trade_id: 8,
            source: "binance_agg_trade".to_owned(),
            target_ts_ms: 2_200_000,
            actual_ts_ms: 2_200_554,
            price: 64_945.20,
            lag_ms: 554,
            timely: true,
            aggressive_buy: Some(true),
            high_price: Some(64_945.20),
            high_ts_ms: Some(1_700_000),
            low_price: Some(64_940.00),
            low_ts_ms: Some(1_650_000),
        },
    )
    .unwrap();

    let card = super::format_crowd_path_settlement_card(&result, 0.57).unwrap();

    assert!(card.contains("[固定结算]"));
    assert!(card.contains("建议方向       DOWN"));
    assert!(card.contains("实际方向       UP"));
    assert!(card.contains("预测结果       失败"));
    assert!(card.contains("触发64941.80 · 结算64945.20"));
    assert!(card.contains("价格变化       +3.40 USDT · +0.52 bps"));
    assert!(card.contains("结算取价       延迟554ms · first-post-boundary-agg-trade.v1"));
    for research_field in [
        "真实路径",
        "二维结算",
        "冻结顺势路径",
        "冻结反向路径",
        "结果核对",
    ] {
        assert!(!card.contains(research_field));
    }
    assert_eq!(card.matches("┌─").count(), 1);
}
