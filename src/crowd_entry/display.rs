use crate::crowd_entry::forecast::{ForecastDirection, ForecastState, IntentScores, ZoneBand};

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
    use crate::crowd_entry::{
        display::format_zone_line,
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
}
