use super::{
    analysis::BtcOptionsPortraitV1,
    large_trades::BtcOptionLargeTradeWindowV1,
    ten_minute::{OptionsStructureBiasV1, derive_ten_minute_options_structure},
};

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
