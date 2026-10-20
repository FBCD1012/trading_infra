use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};

use super::{
    analysis::{
        derive_current_options_structure, BtcOptionsPortraitV1, NearSpotExpiryChainV1,
        NearSpotStrikeRowV1, OptionsStructureConclusionV1, StrikeLiquidityNodeV1,
    },
    large_trades::{BtcOptionLargeTradeWindowV1, BtcOptionTradeV1, LargeTradeClassV1},
    ten_minute::derive_ten_minute_options_structure,
    OptionTypeV1,
};

const TELEGRAM_TEXT_LIMIT: usize = 4_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelegramIntentKindV1 {
    Startup,
    LargeTrade,
    TenMinuteSummary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationOriginV1 {
    LiveStream,
    Recovery,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramIntentV1 {
    pub id: String,
    pub kind: TelegramIntentKindV1,
    pub observed_at_ms: i64,
    pub text: String,
}

pub fn build_startup_intent(observed_at_ms: i64) -> TelegramIntentV1 {
    TelegramIntentV1 {
        id: format!("deribit:options-startup:{observed_at_ms}"),
        kind: TelegramIntentKindV1::Startup,
        observed_at_ms,
        text: "[BTC期权]\nBTC期权采集已启动\n数据源：Deribit\n推送：大单即时 · 趋势每10分钟\n状态：正在连接市场".into(),
    }
}

pub fn build_large_trade_intent(
    venue: &str,
    trade: &BtcOptionTradeV1,
    origin: NotificationOriginV1,
) -> Option<TelegramIntentV1> {
    if origin != NotificationOriginV1::LiveStream || !trade.is_large() {
        return None;
    }
    let label = match trade.classification {
        LargeTradeClassV1::OfficialBlock => "官方 Block",
        LargeTradeClassV1::EmpiricalLarge => "普通大单",
        LargeTradeClassV1::Ordinary | LargeTradeClassV1::Unresolved => return None,
    };
    let option_type = match trade.option_type {
        OptionTypeV1::Call => "CALL",
        OptionTypeV1::Put => "PUT",
    };
    let aggressor = match trade.side {
        Some(1) => "主动买入",
        Some(-1) => "主动卖出",
        None => "方向未知",
        Some(_) => "方向无效",
    };
    let delta_notional = match (trade.side, trade.delta, trade.underlying_price) {
        (Some(side), Some(delta), Some(spot)) => {
            format!(
                "{:+.0} USDT",
                side as f64 * trade.signed_quantity.abs() * delta * spot
            )
        }
        _ => "N/A".into(),
    };
    Some(TelegramIntentV1 {
        id: format!("{venue}:trade:{}", trade.trade_id),
        kind: TelegramIntentKindV1::LargeTrade,
        observed_at_ms: trade.received_time_ms,
        text: limit(format!(
            "[BTC期权大单] {label}\n时间：{} 北京时间\n合约：{}\n类型：{option_type} · {aggressor}\n到期：{} 北京时间 · 行权价：{:.0}\n数量：{:.4} · 权利金：{:.0} USDT\n标的：{} · Delta名义：{}\n来源：{} · RESEARCH ONLY · NO TRADE",
            beijing_time(trade.trade_time_ms),
            trade.symbol,
            beijing_time(trade.expiry_ms),
            trade.strike,
            trade.signed_quantity.abs(),
            trade.premium_notional_usdt,
            optional_number(trade.underlying_price, 2),
            delta_notional,
            venue,
        )),
    })
}

#[derive(Debug, Default)]
pub struct TenMinuteTelegramSchedulerV1 {
    delivered_window_end_ms: Option<i64>,
}

impl TenMinuteTelegramSchedulerV1 {
    pub fn build_summary(
        &mut self,
        portrait: &BtcOptionsPortraitV1,
        near_spot_chains: &[NearSpotExpiryChainV1],
        window: &BtcOptionLargeTradeWindowV1,
    ) -> Option<TelegramIntentV1> {
        if portrait.observed_at_ms < window.window_end_ms
            || self.delivered_window_end_ms == Some(window.window_end_ms)
        {
            return None;
        }
        self.delivered_window_end_ms = Some(window.window_end_ms);
        Some(TelegramIntentV1 {
            id: format!("deribit:options-summary:{}", window.window_end_ms),
            kind: TelegramIntentKindV1::TenMinuteSummary,
            observed_at_ms: portrait.observed_at_ms,
            text: render_ten_minute_summary(portrait, near_spot_chains, window),
        })
    }
}

pub fn render_ten_minute_summary(
    portrait: &BtcOptionsPortraitV1,
    near_spot_chains: &[NearSpotExpiryChainV1],
    window: &BtcOptionLargeTradeWindowV1,
) -> String {
    let structure = derive_current_options_structure(portrait);
    let near_spot = near_spot_chains.first().map(render_nearest_expiry);
    limit(format!(
        "[BTC期权趋势]\n现价：{} · 趋势：{}\n倾向：持仓{} · 近期成交{}\n{}\n{}\n大单：{}",
        optional_number(structure.spot, 0),
        conclusion(structure.conclusion),
        put_call_bias(structure.put_call_open_interest_ratio),
        put_call_bias(structure.put_call_volume_ratio),
        render_expiry_and_ten_minute_range(portrait),
        near_spot.unwrap_or_else(|| format!(
            "上方：{}\n下方：{}",
            render_side_levels(portrait, true),
            render_side_levels(portrait, false),
        )),
        render_large_trade_flow(window),
    ))
}

fn render_expiry_and_ten_minute_range(portrait: &BtcOptionsPortraitV1) -> String {
    let expiry = portrait
        .nearest_expiry_ms
        .filter(|expiry_ms| *expiry_ms > portrait.observed_at_ms)
        .map(|expiry_ms| {
            let total_minutes = (expiry_ms - portrait.observed_at_ms) / 60_000;
            let time = beijing_time(expiry_ms);
            let time = time.get(5..16).unwrap_or(&time);
            format!(
                "最近到期：{time} · 剩余={}小时{}分",
                total_minutes / 60,
                total_minutes % 60,
            )
        })
        .unwrap_or_else(|| "最近到期：N/A".into());
    let range = derive_ten_minute_options_structure(portrait).map_or_else(
        |_| "10分钟P80/P95=N/A（缺少现价或ATM IV）".into(),
        |structure| {
            format!(
                "10分钟P80={:.0}～{:.0} · P95={:.0}～{:.0}（ATM IV隐含）",
                structure.spot - structure.p80_half_width,
                structure.spot + structure.p80_half_width,
                structure.spot - structure.p95_half_width,
                structure.spot + structure.p95_half_width,
            )
        },
    );
    format!("{expiry} · {range}")
}

fn render_nearest_expiry(chain: &NearSpotExpiryChainV1) -> String {
    let above = strongest_nearby_level(chain, true);
    let below = strongest_nearby_level(chain, false);
    format!(
        "最近到期ATM：{:.0}\n上方：{}\n下方：{}",
        chain.atm_strike,
        render_nearby_level(above),
        render_nearby_level(below),
    )
}

fn strongest_nearby_level(
    chain: &NearSpotExpiryChainV1,
    above: bool,
) -> Option<&NearSpotStrikeRowV1> {
    chain
        .rows
        .iter()
        .filter(|row| {
            if above {
                row.strike > chain.spot
            } else {
                row.strike < chain.spot
            }
        })
        .max_by(|left, right| {
            row_open_interest(left)
                .total_cmp(&row_open_interest(right))
                .then_with(|| {
                    (right.strike - chain.spot)
                        .abs()
                        .total_cmp(&(left.strike - chain.spot).abs())
                })
        })
}

fn render_nearby_level(row: Option<&NearSpotStrikeRowV1>) -> String {
    row.map_or_else(
        || "无".into(),
        |row| {
            format!(
                "{:.0}（C{:.0}/P{:.0}）",
                row.strike,
                row.call
                    .as_ref()
                    .and_then(|quote| quote.open_interest)
                    .unwrap_or(0.0),
                row.put
                    .as_ref()
                    .and_then(|quote| quote.open_interest)
                    .unwrap_or(0.0),
            )
        },
    )
}

fn row_open_interest(row: &NearSpotStrikeRowV1) -> f64 {
    row.call
        .as_ref()
        .and_then(|quote| quote.open_interest)
        .unwrap_or(0.0)
        + row
            .put
            .as_ref()
            .and_then(|quote| quote.open_interest)
            .unwrap_or(0.0)
}

fn put_call_bias(ratio: Option<f64>) -> &'static str {
    let Some(ratio) = ratio.filter(|value| value.is_finite() && *value >= 0.0) else {
        return "未知";
    };
    if ratio < 1.0 / 1.2 {
        "偏多"
    } else if ratio > 1.2 {
        "偏空"
    } else {
        "均衡"
    }
}

fn render_side_levels(portrait: &BtcOptionsPortraitV1, above: bool) -> String {
    let Some(spot) = portrait.underlying_price.filter(|price| *price > 0.0) else {
        return "N/A".into();
    };
    let mut levels = portrait
        .strike_liquidity
        .iter()
        .filter(|node| {
            let total = node.call_open_interest + node.put_open_interest;
            total.is_finite()
                && total > 0.0
                && if above {
                    node.strike > spot
                } else {
                    node.strike < spot
                }
        })
        .collect::<Vec<_>>();
    let count = levels.len();
    if count == 0 {
        return "无".into();
    }
    levels.sort_by(|left, right| {
        (right.call_open_interest + right.put_open_interest)
            .total_cmp(&(left.call_open_interest + left.put_open_interest))
            .then_with(|| left.strike.total_cmp(&right.strike))
    });
    let top = levels
        .into_iter()
        .take(2)
        .map(render_level)
        .collect::<Vec<_>>()
        .join(" · ");
    format!("{count}档：{top}")
}

fn render_level(node: &StrikeLiquidityNodeV1) -> String {
    format!(
        "{:.0}（C{:.0}/P{:.0}）",
        node.strike, node.call_open_interest, node.put_open_interest
    )
}

fn render_large_trade_flow(window: &BtcOptionLargeTradeWindowV1) -> String {
    let total = window
        .official_block_count
        .saturating_add(window.empirical_large_count);
    if total == 0 {
        return "无".into();
    }
    let bullish = window.call_buy_count.saturating_add(window.put_sell_count);
    let bearish = window.call_sell_count.saturating_add(window.put_buy_count);
    let bias = match bullish.cmp(&bearish) {
        std::cmp::Ordering::Greater => "订单流偏多",
        std::cmp::Ordering::Less => "订单流偏空",
        std::cmp::Ordering::Equal => "订单流均衡",
    };
    format!(
        "{total}笔 · {bias} · 权利金={:.0} USDT",
        window.large_premium_notional_usdt
    )
}

fn conclusion(value: OptionsStructureConclusionV1) -> &'static str {
    match value {
        OptionsStructureConclusionV1::Bullish => "偏看涨",
        OptionsStructureConclusionV1::Neutral => "中性",
        OptionsStructureConclusionV1::Bearish => "偏看跌",
        OptionsStructureConclusionV1::Conflicting => "证据冲突",
        OptionsStructureConclusionV1::InsufficientData => "数据不足",
    }
}

fn optional_number(value: Option<f64>, decimals: usize) -> String {
    value.map_or_else(|| "N/A".into(), |number| format!("{number:.decimals$}"))
}

fn beijing_time(timestamp_ms: i64) -> String {
    let Some(utc) = DateTime::from_timestamp_millis(timestamp_ms) else {
        return "N/A".into();
    };
    utc.with_timezone(&FixedOffset::east_opt(8 * 60 * 60).expect("valid UTC+8"))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

fn limit(mut text: String) -> String {
    if text.len() > TELEGRAM_TEXT_LIMIT {
        text.truncate(TELEGRAM_TEXT_LIMIT - 1);
        text.push('…');
    }
    text
}
