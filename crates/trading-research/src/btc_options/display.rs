use super::analysis::BtcOptionsPortraitV1;

pub fn render_options_portrait(portrait: &BtcOptionsPortraitV1) -> String {
    format!(
        "[BTC期权] RESEARCH ONLY · NO TRADE\n[行情] 标的={} · 可用合约={} · ATM={} · ATM IV={}\n[结构] 25Δ偏斜={} vol · Put/Call OI={} · Put/Call量={} · Gamma集中={}",
        number(portrait.underlying_price, 2),
        portrait.usable_contracts,
        number(portrait.atm_strike, 0),
        percent(portrait.atm_iv),
        number(portrait.skew_25d_vol_points, 2),
        number(portrait.put_call_open_interest_ratio, 3),
        number(portrait.put_call_volume_ratio, 3),
        number(portrait.gamma_concentration_strike, 0),
    )
}

fn number(value: Option<f64>, decimals: usize) -> String {
    value.map_or_else(|| "N/A".into(), |value| format!("{value:.decimals$}"))
}

fn percent(value: Option<f64>) -> String {
    value.map_or_else(|| "N/A".into(), |value| format!("{:.1}%", value * 100.0))
}
