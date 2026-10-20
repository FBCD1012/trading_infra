use super::{
    analysis::{
        derive_current_options_structure, BtcOptionsPortraitV1, NearSpotExpiryChainV1,
        NearSpotOptionQuoteV1, NearSpotStrikeRowV1, OptionsStructureConclusionV1,
        OptionsStructureEvidenceV1,
    },
    large_trades::BtcOptionLargeTradeWindowV1,
    ten_minute::{derive_ten_minute_options_structure, OptionsStructureBiasV1},
};
use chrono::{DateTime, FixedOffset};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptionsDashboardHealthV1<'a> {
    pub rest: &'a str,
    pub websocket: &'a str,
    pub persistence: &'a str,
    pub ignored_historical_blocks: usize,
}

pub fn render_current_structure_dashboard(
    portrait: &BtcOptionsPortraitV1,
    health: OptionsDashboardHealthV1<'_>,
) -> String {
    render_current_structure_dashboard_inner(portrait, health, None)
}

pub fn render_current_structure_dashboard_with_source(
    portrait: &BtcOptionsPortraitV1,
    health: OptionsDashboardHealthV1<'_>,
    source: &str,
) -> String {
    render_current_structure_dashboard_inner(portrait, health, Some(source))
}

pub fn render_deribit_near_spot_dashboard(
    portrait: &BtcOptionsPortraitV1,
    chains: &[NearSpotExpiryChainV1],
    health: OptionsDashboardHealthV1<'_>,
) -> String {
    let structure = derive_current_options_structure(portrait);
    let mut lines = vec![
        format!(
            "[BTC期权近价链] 来源=Deribit · 时间={} 北京时间 · RESEARCH ONLY · NO TRADE",
            beijing_time(portrait.observed_at_ms)
        ),
        format!(
            "[24小时总览] 现价={} · 结构={} · 持仓{} · 成交{}",
            number(structure.spot, 2),
            conclusion_text(structure.conclusion),
            ratio_bias(structure.put_call_open_interest_ratio),
            ratio_bias(structure.put_call_volume_ratio),
        ),
    ];
    lines.extend(render_ten_minute_probability_lines(portrait));
    for (index, chain) in chains.iter().take(2).enumerate() {
        let label = if index == 0 {
            "最近到期"
        } else {
            "次近到期"
        };
        lines.push(format!(
            "[{label}近价链] 到期={} 北京时间 · 现价={} · ATM={:.0}",
            beijing_time(chain.expiry_ms),
            number(Some(chain.spot), 2),
            chain.atm_strike,
        ));
        lines.push("行权价 | CALL 买/卖 IV 标记 OI | PUT 买/卖 IV 标记 OI".into());
        if chain.rows.is_empty() {
            lines.push("N/A · 该到期日当前无可用近价合约".into());
        } else {
            lines.extend(chain.rows.iter().map(render_near_spot_row));
        }
    }
    if chains.is_empty() {
        lines.push("[近价链] N/A · 当前没有可用的未来到期 BTC 期权".into());
    }
    lines.push(format!(
        "[数据] REST={} · WS={} · 写入={} · 过期Block忽略={}",
        health.rest, health.websocket, health.persistence, health.ignored_historical_blocks,
    ));
    lines.join("\n")
}

fn render_ten_minute_probability_lines(portrait: &BtcOptionsPortraitV1) -> Vec<String> {
    let expiry = portrait
        .nearest_expiry_ms
        .filter(|expiry_ms| *expiry_ms > portrait.observed_at_ms);
    let expiry_line = expiry.map_or_else(
        || "[最近到期] N/A · 当前没有可用的未来到期日".into(),
        |expiry_ms| {
            format!(
                "[最近到期] {} 北京时间 · 剩余={}",
                beijing_time(expiry_ms),
                remaining_duration(expiry_ms - portrait.observed_at_ms),
            )
        },
    );
    let range_line = derive_ten_minute_options_structure(portrait).map_or_else(
        |_| "[未来10分钟概率区间] N/A · 缺少现价或ATM IV".into(),
        |structure| {
            format!(
                "[未来10分钟概率区间] P80={}～{} · P95={}～{} · ATM IV隐含（非方向预测）",
                structure.spot - structure.p80_half_width,
                structure.spot + structure.p80_half_width,
                structure.spot - structure.p95_half_width,
                structure.spot + structure.p95_half_width,
            )
        },
    );
    vec![expiry_line, range_line]
}

fn remaining_duration(duration_ms: i64) -> String {
    let total_minutes = duration_ms.max(0) / 60_000;
    format!("{}小时{}分", total_minutes / 60, total_minutes % 60)
}

fn render_near_spot_row(row: &NearSpotStrikeRowV1) -> String {
    let prefix = if row.is_atm { "ATM " } else { "    " };
    format!(
        "{prefix}{:.0} | {} | {}",
        row.strike,
        render_option_side(row.call.as_ref()),
        render_option_side(row.put.as_ref()),
    )
}

fn render_option_side(quote: Option<&NearSpotOptionQuoteV1>) -> String {
    let Some(quote) = quote else {
        return "—".into();
    };
    format!(
        "{}/{} {} {} {}",
        number(quote.bid_price, 0),
        number(quote.ask_price, 0),
        percent(quote.mark_iv),
        number(quote.mark_price, 0),
        number(quote.open_interest, 0),
    )
}

fn ratio_bias(ratio: Option<f64>) -> &'static str {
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

fn render_current_structure_dashboard_inner(
    portrait: &BtcOptionsPortraitV1,
    health: OptionsDashboardHealthV1<'_>,
    source: Option<&str>,
) -> String {
    let structure = derive_current_options_structure(portrait);
    let oi = structure.oi_concentration.as_ref();
    let gamma = structure.gamma_concentration.as_ref();
    let title = source.map_or_else(
        || {
            format!(
                "[BTC期权结构] 时间={} 北京时间 · RESEARCH ONLY · NO TRADE",
                beijing_time(portrait.observed_at_ms)
            )
        },
        |source| {
            format!(
                "[BTC期权结构] 来源={} · 时间={} 北京时间 · RESEARCH ONLY · NO TRADE",
                source,
                beijing_time(portrait.observed_at_ms)
            )
        },
    );
    [
        title,
        format!(
            "[现价] BTC={} · 可用合约={}",
            number(structure.spot, 2),
            portrait.usable_contracts
        ),
        format!(
            "[OI聚集] 行权价={} · 总量={} · Call={} · Put={} · 距现价={}",
            number(oi.map(|node| node.strike), 0),
            number(oi.map(|node| node.total_open_interest), 0),
            number(oi.map(|node| node.call_open_interest), 0),
            number(oi.map(|node| node.put_open_interest), 0),
            signed_bps(oi.map(|node| node.distance_bps)),
        ),
        format!(
            "[Gamma聚集] 行权价={} · Γ×OI={} · 距现价={}",
            number(gamma.map(|node| node.strike), 0),
            number(gamma.map(|node| node.gamma_open_interest), 4),
            signed_bps(gamma.map(|node| node.distance_bps)),
        ),
        format!(
            "[结构结论] {} · 证据={} · P/C OI={} · P/C量={} · 25Δ偏斜={}vol",
            conclusion_text(structure.conclusion),
            evidence_text(&structure.evidence),
            number(structure.put_call_open_interest_ratio, 2),
            number(structure.put_call_volume_ratio, 2),
            number(structure.skew_25d_vol_points, 2),
        ),
        format!(
            "[数据] REST={} · WS={} · 写入={} · 过期Block忽略={}",
            health.rest, health.websocket, health.persistence, health.ignored_historical_blocks,
        ),
    ]
    .join("\n")
}

fn beijing_time(timestamp_ms: i64) -> String {
    let Some(utc) = DateTime::from_timestamp_millis(timestamp_ms) else {
        return "N/A".into();
    };
    let offset = FixedOffset::east_opt(8 * 60 * 60).expect("UTC+8 is a valid fixed offset");
    utc.with_timezone(&offset)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

pub fn render_dashboard_frame(dashboard: &str, interactive: bool, redraw: bool) -> String {
    if !interactive || !redraw {
        return format!("{dashboard}\n");
    }
    let rows = dashboard.lines().count();
    let mut frame = format!("\x1b[{rows}A");
    for line in dashboard.lines() {
        frame.push_str("\r\x1b[2K");
        frame.push_str(line);
        frame.push('\n');
    }
    frame
}

pub fn render_large_trade_window(window: &BtcOptionLargeTradeWindowV1) -> String {
    format!(
        "[期权大单10m] 官方Block={} · 普通大单={} · 大单权利金={:.0}USDT · CALL买/卖={}/{} · PUT买/卖={}/{} · Delta名义={} · Delta缺失={}",
        window.official_block_count,
        window.empirical_large_count,
        window.large_premium_notional_usdt,
        window.call_buy_count,
        window.call_sell_count,
        window.put_buy_count,
        window.put_sell_count,
        signed_number(window.signed_delta_notional_usdt),
        window.missing_delta_count,
    )
}

pub fn render_options_live_line(
    portrait: &BtcOptionsPortraitV1,
    window: &BtcOptionLargeTradeWindowV1,
    persistence: &str,
) -> String {
    format!(
        "[实时] BTC={} · 合约={} · 官方Block={} · 普通大单={} · 权利金={:.0}USDT · 写入={persistence}",
        number(portrait.underlying_price, 2),
        portrait.usable_contracts,
        window.official_block_count,
        window.empirical_large_count,
        window.large_premium_notional_usdt,
    )
}

pub fn render_options_portrait(portrait: &BtcOptionsPortraitV1) -> String {
    let mut output = format!(
        "[BTC期权] RESEARCH ONLY · NO TRADE\n[行情] 标的={} · 可用合约={} · ATM={} · ATM IV={}\n[结构] 25Δ偏斜={} vol · Put/Call OI={} · Put/Call量={} · Gamma集中={}",
        number(portrait.underlying_price, 2),
        portrait.usable_contracts,
        number(portrait.atm_strike, 0),
        percent(portrait.atm_iv),
        number(portrait.skew_25d_vol_points, 2),
        number(portrait.put_call_open_interest_ratio, 3),
        number(portrait.put_call_volume_ratio, 3),
        number(portrait.gamma_concentration_strike, 0),
    );
    if let Ok(structure) = derive_ten_minute_options_structure(portrait) {
        output.push_str(&format!(
            "\n[10分钟] 隐含P50=±{} · P80=±{} · P95=±{} · OI聚集={} · Gamma聚集={} · 结构={} · 概率=等待Future OOS校准",
            number(Some(structure.p50_half_width), 1), number(Some(structure.p80_half_width), 1),
            number(Some(structure.p95_half_width), 1), number(structure.oi_center_strike, 0),
            number(structure.gamma_center_strike, 0), bias_text(structure.structure_bias),
        ));
    }
    output
}

fn bias_text(value: OptionsStructureBiasV1) -> &'static str {
    match value {
        OptionsStructureBiasV1::AboveSpot => "聚集区在现价上方",
        OptionsStructureBiasV1::BelowSpot => "聚集区在现价下方",
        OptionsStructureBiasV1::Balanced => "现价附近均衡",
    }
}

fn number(value: Option<f64>, decimals: usize) -> String {
    value.map_or_else(|| "N/A".into(), |value| format!("{value:.decimals$}"))
}

fn percent(value: Option<f64>) -> String {
    value.map_or_else(|| "N/A".into(), |value| format!("{:.1}%", value * 100.0))
}

fn signed_number(value: Option<f64>) -> String {
    value.map_or_else(|| "N/A".into(), |value| format!("{value:+.0}"))
}

fn signed_bps(value: Option<f64>) -> String {
    value.map_or_else(|| "N/A".into(), |value| format!("{value:+.1}bps"))
}

fn conclusion_text(value: OptionsStructureConclusionV1) -> &'static str {
    match value {
        OptionsStructureConclusionV1::Bullish => "偏看涨",
        OptionsStructureConclusionV1::Neutral => "中性",
        OptionsStructureConclusionV1::Bearish => "偏看跌",
        OptionsStructureConclusionV1::Conflicting => "证据冲突",
        OptionsStructureConclusionV1::InsufficientData => "数据不足",
    }
}

fn evidence_text(evidence: &[OptionsStructureEvidenceV1]) -> String {
    if evidence.is_empty() {
        return "无方向证据".into();
    }
    evidence
        .iter()
        .map(|reason| match reason {
            OptionsStructureEvidenceV1::PutCallOpenInterestBullish => "OI偏多",
            OptionsStructureEvidenceV1::PutCallOpenInterestBearish => "OI偏空",
            OptionsStructureEvidenceV1::PutCallVolumeBullish => "成交量偏多",
            OptionsStructureEvidenceV1::PutCallVolumeBearish => "成交量偏空",
            OptionsStructureEvidenceV1::PutCallSkewBullish => "25Δ偏斜偏多",
            OptionsStructureEvidenceV1::PutCallSkewBearish => "25Δ偏斜偏空",
        })
        .collect::<Vec<_>>()
        .join("/")
}
