use trading_core::liquidity_domain::VolumeProfilePosition;

pub(crate) fn compact_duration(seconds: u64) -> String {
    if seconds >= 3_600 {
        format!("{:.1}h", seconds as f64 / 3_600.0)
    } else {
        format!("{}m", seconds / 60)
    }
}

pub(crate) fn compact_usdt(value: f64) -> String {
    let abs = value.abs();
    if abs >= 1_000_000.0 {
        format!("{:.2}M", value / 1_000_000.0)
    } else if abs >= 1_000.0 {
        format!("{:.1}K", value / 1_000.0)
    } else {
        format!("{value:.0}")
    }
}

pub(crate) fn signed_compact_usdt(value: f64) -> String {
    if value >= 0.0 {
        format!("+{}", compact_usdt(value))
    } else {
        format!("-{}", compact_usdt(value.abs()))
    }
}

pub(crate) fn volume_profile_position(position: VolumeProfilePosition) -> &'static str {
    match position {
        VolumeProfilePosition::BelowValueArea => "价值区下方",
        VolumeProfilePosition::InsideValueArea => "价值区内",
        VolumeProfilePosition::AboveValueArea => "价值区上方",
        VolumeProfilePosition::Unknown => "未知",
    }
}

#[cfg(test)]
mod tests {
    use trading_core::liquidity_domain::VolumeProfilePosition;

    use super::{compact_duration, compact_usdt, volume_profile_position};

    #[test]
    fn shared_runtime_display_formats_preserve_existing_text() {
        assert_eq!(compact_duration(3_661), "1.0h");
        assert_eq!(compact_duration(599), "9m");
        assert_eq!(compact_usdt(1_250_000.0), "1.25M");
        assert_eq!(compact_usdt(12_500.0), "12.5K");
        assert_eq!(
            volume_profile_position(VolumeProfilePosition::InsideValueArea),
            "价值区内"
        );
    }
}
