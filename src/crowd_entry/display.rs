use std::path::Path;

use chrono::{Local, TimeZone};

use crate::{
    crowd_entry::{
        advice::{AdviceAction, StructuralAdviceV1},
        features::ZoneFeaturesV1,
        forecast::{ForecastDirection, ForecastDraft, ZoneSource},
        intensity::{IntentAssessment, IntentReason, ScoreContribution},
    },
    liquidity::domain::types::DepthPressure,
};

pub struct CrowdEntryDisplayData<'a> {
    pub draft: &'a ForecastDraft,
    pub features: &'a ZoneFeaturesV1,
    pub assessment: &'a IntentAssessment,
    pub advice: Option<&'a StructuralAdviceV1>,
    pub observed_at_ms: i64,
}

pub fn format_ready_line(symbol: &str, output_dir: &Path) -> String {
    format!(
        "[就绪] Crowd Entry · {symbol} · 十分钟研究 · 输出 {}",
        output_dir.display()
    )
}

pub const fn format_paused_line() -> &'static str {
    "[暂停] 盘口数据不完整 · 不登记新样本"
}

pub const fn format_resumed_line() -> &'static str {
    "[恢复] 盘口数据恢复 · 继续观察"
}

pub fn format_registered_block(data: CrowdEntryDisplayData<'_>) -> String {
    let mut lines = vec![format!(
        "┌─ {} ─────────────────────",
        crowd_zone_title(data.draft.direction)
    )];
    lines.extend(common_evidence_lines(&data));
    lines.push(format!(
        "│ 依据       {}",
        contribution_labels(selected_contributions(
            data.assessment,
            data.draft.direction
        ))
    ));
    if let Some(advice) = data.advice {
        lines.extend(advice_lines(advice));
    }
    lines.push(format!(
        "│ 结算       {} · 剩余{}秒 · 固定十分钟",
        local_time(data.draft.target_ts_ms),
        remaining_secs(data.draft.target_ts_ms, data.observed_at_ms),
    ));
    lines.push(if data.advice.is_some() {
        "│ 状态       已登记 · 建议与结构概率冻结 · 后续只记录路径".to_owned()
    } else {
        "│ 状态       已登记 · 首次方向冻结 · 后续只记录路径".to_owned()
    });
    lines.push("└────────────────────────────────────────".to_owned());
    lines.join("\n")
}

pub fn format_reversal_block(data: CrowdEntryDisplayData<'_>, frozen: ForecastDirection) -> String {
    let mut lines = vec!["┌─ 首次反向证据 ───────────────────────────".to_owned()];
    lines.push(format!(
        "│ 区域       {:.2}–{:.2}",
        data.draft.zone.lower, data.draft.zone.upper
    ));
    lines.push(format!("│ 冻结方向   {}", crowd_entry_label(frozen)));
    lines.push(format!(
        "│ 当前证据   {} · 多{} / 空{}（证据分，非概率）",
        intent_strength_label(data.draft.direction),
        data.assessment.scores.long,
        data.assessment.scores.short,
    ));
    lines.extend(market_evidence_lines(&data));
    lines.push(format!(
        "│ 当前依据   {}",
        contribution_labels(selected_contributions(
            data.assessment,
            data.draft.direction
        ))
    ));
    lines.push(format!(
        "│ 结算       {} · 剩余{}秒 · 固定十分钟",
        local_time(data.draft.target_ts_ms),
        remaining_secs(data.draft.target_ts_ms, data.observed_at_ms),
    ));
    lines.push(
        "│ 处理       只更新路径 · 不重复登记 · 建议与结构概率保持首次冻结 · 结算时间不变"
            .to_owned(),
    );
    lines.push("└────────────────────────────────────────".to_owned());
    lines.join("\n")
}

pub fn format_conflict_block(data: CrowdEntryDisplayData<'_>) -> String {
    let mut lines = vec!["┌─ 多空证据冲突 ───────────────────────────".to_owned()];
    lines.push(format!(
        "│ 区域       {:.2}–{:.2}",
        data.draft.zone.lower, data.draft.zone.upper
    ));
    lines.push(format!(
        "│ 判断       多{} / 空{}（证据分，非概率） · 方向不明 · 不登记",
        data.assessment.scores.long, data.assessment.scores.short,
    ));
    lines.extend(market_evidence_lines(&data));
    lines.push(format!(
        "│ 多方依据   {}",
        contribution_labels(&data.assessment.long_contributions)
    ));
    lines.push(format!(
        "│ 空方依据   {}",
        contribution_labels(&data.assessment.short_contributions)
    ));
    lines.push(format!(
        "│ 结算窗口   {} · 剩余{}秒",
        local_time(data.draft.target_ts_ms),
        remaining_secs(data.draft.target_ts_ms, data.observed_at_ms),
    ));
    lines.push("└────────────────────────────────────────".to_owned());
    lines.join("\n")
}

fn common_evidence_lines(data: &CrowdEntryDisplayData<'_>) -> Vec<String> {
    let mut lines = vec![format!(
        "│ 区域       {:.2}–{:.2}",
        data.draft.zone.lower, data.draft.zone.upper
    )];
    lines.push(format!(
        "│ 当前价格   {:.2} · {} · 距中心 {:+.1}bps",
        data.features.current_price,
        if data.features.inside_zone {
            "位于区域内"
        } else {
            "位于区域外"
        },
        data.features.zone_distance_bps,
    ));
    lines.push(format!(
        "│ 判断       {} · 多{} / 空{}（证据分，非概率）",
        intent_strength_label(data.draft.direction),
        data.assessment.scores.long,
        data.assessment.scores.short,
    ));
    lines.extend(market_evidence_lines(data));
    lines
}

fn market_evidence_lines(data: &CrowdEntryDisplayData<'_>) -> Vec<String> {
    vec![
        format!(
            "│ 订单流     买方加速 {} · 卖方加速 {}",
            multiple(data.features.aggressive_buy_acceleration),
            multiple(data.features.aggressive_sell_acceleration),
        ),
        format!(
            "│ CVD/价格   60秒CVD {} · 60秒位移 {}",
            signed_value(data.features.cvd_delta_60s, 2, " BTC"),
            signed_value(data.features.price_change_60s_bps, 2, "bps"),
        ),
        format!("│ OI         {}", oi_label(data.features)),
        format!(
            "│ 盘口       买盘变化 {} · 卖盘变化 {} · {}",
            signed_value(data.features.bid_change_pct_30s, 1, "%"),
            signed_value(data.features.ask_change_pct_30s, 1, "%"),
            depth_pressure_label(data.features.depth_pressure),
        ),
        format!(
            "│ 区域来源   {}",
            data.draft
                .sources
                .iter()
                .map(|source| zone_source_label(*source))
                .collect::<Vec<_>>()
                .join(" + ")
        ),
    ]
}

fn advice_lines(advice: &StructuralAdviceV1) -> Vec<String> {
    vec![
        format!("│ 研究建议   {}", advice_action_label(advice.action)),
        format!(
            "│ 结构概率   UP {:.1}% / DOWN {:.1}%",
            advice.structural_up_probability * 100.0,
            advice.structural_down_probability * 100.0,
        ),
        "│ 概率性质   当前区域结构测算 · 未经过历史校准".to_owned(),
        format!(
            "│ 触发依据   {}",
            advice
                .reason_codes
                .iter()
                .map(|reason| advice_reason_label(reason))
                .collect::<Vec<_>>()
                .join(" + ")
        ),
        format!("│ 数据折扣   {}", advice_missing_label(advice)),
    ]
}

const fn advice_action_label(action: AdviceAction) -> &'static str {
    match action {
        AdviceAction::FollowUp => "UP · 跟随散户买方订单流",
        AdviceAction::FollowDown => "DOWN · 跟随散户卖方订单流",
        AdviceAction::FadeUp => "UP · 散户空单遭到吸收，反向处理",
        AdviceAction::FadeDown => "DOWN · 散户多单遭到吸收，反向处理",
        AdviceAction::Observe => "观望 · 当前结构不足以给出方向",
    }
}

fn advice_reason_label(reason: &str) -> &str {
    match reason {
        "price_up" => "价格上移",
        "price_down" => "价格下移",
        "buy_depth_strengthening" => "买方深度增强",
        "sell_depth_strengthening" => "卖方深度增强",
        "ask_liquidity_withdrawal" => "卖盘撤出",
        "bid_liquidity_withdrawal" => "买盘撤出",
        "response_neutral" => "市场响应中性",
        _ => reason,
    }
}

fn advice_missing_label(advice: &StructuralAdviceV1) -> String {
    if advice.missing_data_codes.is_empty() {
        return "无 · 数据完整".to_owned();
    }
    let missing = advice
        .missing_data_codes
        .iter()
        .map(|code| match code.as_str() {
            "oi" => "OI不可用",
            "depth" => "盘口深度不可用",
            _ => code,
        })
        .collect::<Vec<_>>()
        .join(" + ");
    format!("{missing} · 概率已向50%收缩")
}

fn selected_contributions(
    assessment: &IntentAssessment,
    direction: ForecastDirection,
) -> &[ScoreContribution] {
    match direction {
        ForecastDirection::Long => &assessment.long_contributions,
        ForecastDirection::Short => &assessment.short_contributions,
    }
}

fn contribution_labels(contributions: &[ScoreContribution]) -> String {
    if contributions.is_empty() {
        return "无正向证据".to_owned();
    }
    contributions
        .iter()
        .map(|item| intent_reason_label(item.reason))
        .collect::<Vec<_>>()
        .join(" + ")
}

fn multiple(value: Option<f64>) -> String {
    value.map_or_else(|| "不可用".to_owned(), |value| format!("{value:.2}x"))
}

fn signed_value(value: Option<f64>, precision: usize, suffix: &str) -> String {
    value.map_or_else(
        || "不可用".to_owned(),
        |value| format!("{value:+.*}{suffix}", precision),
    )
}

fn oi_label(features: &ZoneFeaturesV1) -> String {
    if features.oi_is_stale {
        return features.oi_age_ms.map_or_else(
            || "已过期".to_owned(),
            |age| format!("已过期 · 数据年龄 {:.1}s", age as f64 / 1_000.0),
        );
    }
    let Some(change) = features.oi_change_pct else {
        return "不可用".to_owned();
    };
    features.oi_age_ms.map_or_else(
        || format!("{change:+.3}%"),
        |age| format!("{change:+.3}% · 数据年龄 {:.1}s", age as f64 / 1_000.0),
    )
}

fn remaining_secs(target_ts_ms: i64, observed_at_ms: i64) -> i64 {
    target_ts_ms
        .saturating_sub(observed_at_ms)
        .max(0)
        .div_euclid(1_000)
}

fn local_time(timestamp_ms: i64) -> String {
    Local
        .timestamp_millis_opt(timestamp_ms)
        .single()
        .map(|timestamp| timestamp.format("%H:%M:%S").to_string())
        .unwrap_or_else(|| timestamp_ms.to_string())
}

const fn crowd_zone_title(direction: ForecastDirection) -> &'static str {
    match direction {
        ForecastDirection::Long => "疑似散户多单开仓区",
        ForecastDirection::Short => "疑似散户空单开仓区",
    }
}

const fn crowd_entry_label(direction: ForecastDirection) -> &'static str {
    match direction {
        ForecastDirection::Long => "疑似散户多单开仓",
        ForecastDirection::Short => "疑似散户空单开仓",
    }
}

const fn intent_strength_label(direction: ForecastDirection) -> &'static str {
    match direction {
        ForecastDirection::Long => "激进买方开仓意图更强",
        ForecastDirection::Short => "激进卖方开仓意图更强",
    }
}

const fn zone_source_label(source: ZoneSource) -> &'static str {
    match source {
        ZoneSource::Round => "整数关口",
        ZoneSource::HalfRound => "半整数关口",
        ZoneSource::RangeHigh => "区间高点",
        ZoneSource::RangeLow => "区间低点",
        ZoneSource::WindowHigh => "窗口高点",
        ZoneSource::WindowLow => "窗口低点",
        ZoneSource::VolumePoc => "成交量控制点",
        ZoneSource::VolumeValueHigh => "成交量价值区上沿",
        ZoneSource::VolumeValueLow => "成交量价值区下沿",
        ZoneSource::HighVolumeNode => "高成交量节点",
    }
}

const fn intent_reason_label(reason: IntentReason) -> &'static str {
    match reason {
        IntentReason::PriceInsideZone => "进入区域",
        IntentReason::AggressiveBuyAcceleration => "买方加速",
        IntentReason::AggressiveSellAcceleration => "卖方加速",
        IntentReason::PositiveCvd => "CVD为正",
        IntentReason::NegativeCvd => "CVD为负",
        IntentReason::PositivePriceDisplacement => "价格上移",
        IntentReason::NegativePriceDisplacement => "价格下移",
        IntentReason::OpenInterestExpansion => "OI扩张",
        IntentReason::AskLiquidityWithdrawal => "卖盘撤出",
        IntentReason::BidLiquidityWithdrawal => "买盘撤出",
        IntentReason::BuyDepthPressure => "买方深度增强",
        IntentReason::SellDepthPressure => "卖方深度增强",
    }
}

const fn depth_pressure_label(pressure: DepthPressure) -> &'static str {
    match pressure {
        DepthPressure::BuyStrengthening => "买方增强",
        DepthPressure::SellStrengthening => "卖方增强",
        DepthPressure::Mixed => "多空混合",
        DepthPressure::Unavailable => "不可用",
    }
}

pub const fn format_exit_line() -> &'static str {
    "[退出] Crowd Entry 已停止"
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::crowd_entry::{
        advice::estimate_structural_advice,
        display::{
            CrowdEntryDisplayData, format_conflict_block, format_exit_line, format_paused_line,
            format_ready_line, format_registered_block, format_resumed_line, format_reversal_block,
        },
        features::ZoneFeaturesV1,
        forecast::{
            ForecastDirection, ForecastDraft, ForecastId, IntentScores, ZoneBand, ZoneId,
            ZoneSource,
        },
        intensity::{
            INTENSITY_VERSION, IntentAssessment, IntentDisposition, IntentReason, ScoreContribution,
        },
    };
    use crate::liquidity::domain::types::DepthPressure;

    fn draft(direction: ForecastDirection) -> ForecastDraft {
        let zone = ZoneBand::normalized(100_000.0, 5.0).unwrap();
        let zone_id = ZoneId::new(1_200_000, zone, ZoneSource::RangeHigh).unwrap();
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
            scores: IntentScores {
                long: 90,
                short: 20,
            },
            signal_ts_ms: 1_650_000,
            window_start_ms: 1_200_000,
            target_ts_ms: 1_800_000,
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

    fn assessment(disposition: IntentDisposition) -> IntentAssessment {
        IntentAssessment {
            intensity_version: INTENSITY_VERSION.to_owned(),
            disposition,
            scores: IntentScores {
                long: 90,
                short: 20,
            },
            long_contributions: vec![
                ScoreContribution {
                    reason: IntentReason::PriceInsideZone,
                    points: 20,
                },
                ScoreContribution {
                    reason: IntentReason::AggressiveBuyAcceleration,
                    points: 30,
                },
                ScoreContribution {
                    reason: IntentReason::OpenInterestExpansion,
                    points: 15,
                },
                ScoreContribution {
                    reason: IntentReason::AskLiquidityWithdrawal,
                    points: 25,
                },
            ],
            short_contributions: vec![ScoreContribution {
                reason: IntentReason::PriceInsideZone,
                points: 20,
            }],
            blockers: Vec::new(),
            registration_eligible: !matches!(disposition, IntentDisposition::Conflict),
        }
    }

    #[test]
    fn operational_events_are_concise_chinese_lines() {
        assert_eq!(
            format_ready_line("BTCUSDT", Path::new("logs/crowd_entry_forecast")),
            "[就绪] Crowd Entry · BTCUSDT · 十分钟研究 · 输出 logs/crowd_entry_forecast"
        );
        assert_eq!(format_paused_line(), "[暂停] 盘口数据不完整 · 不登记新样本");
        assert_eq!(format_resumed_line(), "[恢复] 盘口数据恢复 · 继续观察");
        assert_eq!(format_exit_line(), "[退出] Crowd Entry 已停止");
    }

    #[test]
    fn registration_block_explains_crowd_side_and_raw_evidence() {
        let draft = draft(ForecastDirection::Long);
        let features = features();
        let assessment = assessment(IntentDisposition::Long);
        let advice = estimate_structural_advice(&draft, &features).unwrap();
        let block = format_registered_block(CrowdEntryDisplayData {
            draft: &draft,
            features: &features,
            assessment: &assessment,
            advice: Some(&advice),
            observed_at_ms: 1_650_000,
        });

        assert!(block.contains("疑似散户多单开仓区"));
        assert!(block.contains("证据分，非概率"));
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
        assert!(block.contains("价格上移 + 买方深度增强 + 卖盘撤出"));
        assert!(block.contains("建议与结构概率冻结"));
    }

    #[test]
    fn short_reversal_and_conflict_are_explicit_data_blocks() {
        let mut draft = draft(ForecastDirection::Short);
        draft.scores = IntentScores {
            long: 35,
            short: 95,
        };
        let features = features();
        let mut assessment = assessment(IntentDisposition::Short);
        assessment.scores = draft.scores;
        let data = CrowdEntryDisplayData {
            draft: &draft,
            features: &features,
            assessment: &assessment,
            advice: None,
            observed_at_ms: 1_650_000,
        };
        let reversal = format_reversal_block(data, ForecastDirection::Long);

        assert!(reversal.contains("首次反向证据"));
        assert!(reversal.contains("冻结方向   疑似散户多单开仓"));
        assert!(reversal.contains("当前证据   激进卖方开仓意图更强"));
        assert!(reversal.contains("不重复登记"));
        assert!(reversal.contains("建议与结构概率保持首次冻结"));
        assert!(!reversal.contains("研究建议"));

        assessment.disposition = IntentDisposition::Conflict;
        assessment.scores = IntentScores {
            long: 75,
            short: 75,
        };
        let conflict = format_conflict_block(CrowdEntryDisplayData {
            draft: &draft,
            features: &features,
            assessment: &assessment,
            advice: None,
            observed_at_ms: 1_650_000,
        });
        assert!(conflict.contains("多空证据冲突"));
        assert!(conflict.contains("多75 / 空75"));
        assert!(conflict.contains("方向不明 · 不登记"));
        assert!(!conflict.contains("direction="));
    }

    #[test]
    fn unavailable_and_stale_oi_are_not_formatted_as_zero() {
        let draft = draft(ForecastDirection::Long);
        let assessment = assessment(IntentDisposition::Long);
        let mut missing = features();
        missing.oi_change_pct = None;
        missing.oi_age_ms = None;
        let missing_block = format_registered_block(CrowdEntryDisplayData {
            draft: &draft,
            features: &missing,
            assessment: &assessment,
            advice: None,
            observed_at_ms: 1_650_000,
        });
        assert!(missing_block.contains("OI         不可用"));

        missing.oi_is_stale = true;
        missing.oi_age_ms = Some(130_000);
        let stale_block = format_registered_block(CrowdEntryDisplayData {
            draft: &draft,
            features: &missing,
            assessment: &assessment,
            advice: None,
            observed_at_ms: 1_650_000,
        });
        assert!(stale_block.contains("OI         已过期 · 数据年龄 130.0s"));
    }
}
