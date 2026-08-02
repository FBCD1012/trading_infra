use std::path::Path;

use crate::crowd_entry::forecast::{ForecastDirection, ForecastState, IntentScores, ZoneBand};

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

pub fn format_registered_line(
    zone: &ZoneBand,
    direction: ForecastDirection,
    scores: IntentScores,
) -> String {
    format!(
        "[登记] 区域 {:.2}–{:.2} · 首次方向 {} · 多{}/空{} · 10分钟结算",
        zone.lower,
        zone.upper,
        direction_label(direction),
        scores.long,
        scores.short,
    )
}

pub fn format_conflict_line(zone: &ZoneBand, scores: IntentScores) -> String {
    format!(
        "[冲突] 区域 {:.2}–{:.2} · 多{}/空{} · 方向不明 · 不登记",
        zone.lower, zone.upper, scores.long, scores.short,
    )
}

pub fn format_reversal_line(
    zone: &ZoneBand,
    frozen: ForecastDirection,
    latest: ForecastDirection,
    scores: IntentScores,
) -> String {
    format!(
        "[翻转] 区域 {:.2}–{:.2} · 首次{} → 当前{} · 多{}/空{} · 只更新路径",
        zone.lower,
        zone.upper,
        direction_label(frozen),
        direction_label(latest),
        scores.long,
        scores.short,
    )
}

pub const fn format_exit_line() -> &'static str {
    "[退出] Crowd Entry 已停止"
}

const fn direction_label(direction: ForecastDirection) -> &'static str {
    match direction {
        ForecastDirection::Long => "多",
        ForecastDirection::Short => "空",
    }
}

pub fn format_zone_line(
    zone: &ZoneBand,
    direction: ForecastDirection,
    scores: IntentScores,
    state: ForecastState,
) -> String {
    format!(
        "zone={:.2}-{:.2} direction={} long_score={} short_score={} state={}",
        zone.lower,
        zone.upper,
        direction.as_str().to_ascii_uppercase(),
        scores.long,
        scores.short,
        state_label(state),
    )
}

const fn state_label(state: ForecastState) -> &'static str {
    match state {
        ForecastState::Watching => "WATCHING",
        ForecastState::Conflict => "CONFLICT",
        ForecastState::Registered => "REGISTERED",
        ForecastState::Settled => "SETTLED",
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::crowd_entry::{
        display::{
            format_conflict_line, format_exit_line, format_paused_line, format_ready_line,
            format_registered_line, format_resumed_line, format_reversal_line, format_zone_line,
        },
        forecast::{ForecastDirection, ForecastState, IntentScores, ZoneBand},
    };

    #[test]
    fn terminal_line_labels_values_as_scores_not_probabilities() {
        let zone = ZoneBand::normalized(100_000.0, 5.0).unwrap();
        let line = format_zone_line(
            &zone,
            ForecastDirection::Long,
            IntentScores {
                long: 82,
                short: 25,
            },
            ForecastState::Registered,
        );

        assert!(line.contains("direction=LONG"));
        assert!(line.contains("long_score=82"));
        assert!(line.contains("short_score=25"));
        assert!(!line.to_ascii_lowercase().contains("probability"));
    }

    #[test]
    fn operational_events_are_concise_chinese_lines() {
        let zone = ZoneBand::normalized(63_350.0, 5.0).unwrap();
        let scores = IntentScores {
            long: 75,
            short: 45,
        };

        assert_eq!(
            format_ready_line("BTCUSDT", Path::new("logs/crowd_entry_forecast")),
            "[就绪] Crowd Entry · BTCUSDT · 十分钟研究 · 输出 logs/crowd_entry_forecast"
        );
        assert_eq!(
            format_paused_line(),
            "[暂停] 盘口数据不完整 · 不登记新样本"
        );
        assert_eq!(
            format_resumed_line(),
            "[恢复] 盘口数据恢复 · 继续观察"
        );
        assert!(format_registered_line(&zone, ForecastDirection::Long, scores)
            .contains("[登记] 区域"));
        assert_eq!(format_exit_line(), "[退出] Crowd Entry 已停止");
    }

    #[test]
    fn conflict_is_one_observation_line_not_two_directional_signals() {
        let zone = ZoneBand::normalized(63_350.0, 5.0).unwrap();
        let line = format_conflict_line(
            &zone,
            IntentScores {
                long: 75,
                short: 75,
            },
        );

        assert!(line.starts_with("[冲突] 区域"));
        assert!(line.contains("多75/空75"));
        assert!(line.contains("方向不明 · 不登记"));
        assert!(!line.contains("direction="));
    }

    #[test]
    fn reversal_explains_frozen_and_latest_direction() {
        let zone = ZoneBand::normalized(63_350.0, 5.0).unwrap();
        let line = format_reversal_line(
            &zone,
            ForecastDirection::Long,
            ForecastDirection::Short,
            IntentScores {
                long: 35,
                short: 95,
            },
        );

        assert!(line.starts_with("[翻转] 区域"));
        assert!(line.contains("首次多 → 当前空"));
        assert!(line.contains("只更新路径"));
    }
}
