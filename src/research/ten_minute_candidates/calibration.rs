use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::features::CandidateObservation;

const HOUR_MS: i64 = 3_600_000;
const DAY_HOURS: i64 = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum MarketSession {
    Asia,
    Europe,
    Us,
}

impl MarketSession {
    pub const ALL: [Self; 3] = [Self::Asia, Self::Europe, Self::Us];

    fn label(self) -> &'static str {
        match self {
            Self::Asia => "Asia",
            Self::Europe => "Europe",
            Self::Us => "US",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CalibrationStatus {
    Provisional,
    ReadyToFreeze,
    Frozen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CalibrationRequirements {
    pub min_events: usize,
    pub min_span_hours: u64,
    pub min_events_per_session: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalibrationReadiness {
    pub status: CalibrationStatus,
    pub distinct_events: usize,
    pub span_hours: f64,
    pub session_events: BTreeMap<MarketSession, usize>,
    pub blockers: Vec<String>,
}

pub fn market_session(timestamp_ms: i64) -> MarketSession {
    let hour = timestamp_ms.div_euclid(HOUR_MS).rem_euclid(DAY_HOURS);
    match hour {
        0..=7 => MarketSession::Asia,
        8..=15 => MarketSession::Europe,
        _ => MarketSession::Us,
    }
}

pub fn evaluate_calibration_readiness(
    observations: &[CandidateObservation],
    requirements: CalibrationRequirements,
) -> CalibrationReadiness {
    let mut events = BTreeMap::<&str, i64>::new();
    for observation in observations {
        events
            .entry(observation.event_cluster_id.as_str())
            .and_modify(|timestamp| *timestamp = (*timestamp).min(observation.target_markout_ms))
            .or_insert(observation.target_markout_ms);
    }

    let distinct_events = events.len();
    let first_ms = events.values().min().copied();
    let last_ms = events.values().max().copied();
    let span_hours = first_ms
        .zip(last_ms)
        .map(|(first, last)| last.saturating_sub(first) as f64 / HOUR_MS as f64)
        .unwrap_or(0.0);
    let mut session_events = MarketSession::ALL
        .into_iter()
        .map(|session| (session, 0))
        .collect::<BTreeMap<_, _>>();
    for timestamp_ms in events.values() {
        *session_events
            .entry(market_session(*timestamp_ms))
            .or_default() += 1;
    }

    let mut blockers = Vec::new();
    if distinct_events < requirements.min_events {
        blockers.push(format!("events<{}", requirements.min_events));
    }
    if span_hours + f64::EPSILON < requirements.min_span_hours as f64 {
        blockers.push(format!("span<{}h", requirements.min_span_hours));
    }
    for session in MarketSession::ALL {
        if session_events[&session] < requirements.min_events_per_session {
            blockers.push(format!(
                "session:{}<{}",
                session.label(),
                requirements.min_events_per_session
            ));
        }
    }

    CalibrationReadiness {
        status: if blockers.is_empty() {
            CalibrationStatus::ReadyToFreeze
        } else {
            CalibrationStatus::Provisional
        },
        distinct_events,
        span_hours,
        session_events,
        blockers,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::research::ten_minute_candidates::{
        calibration::{
            CalibrationRequirements, CalibrationStatus, MarketSession,
            evaluate_calibration_readiness,
        },
        features::{CandidateFeature, CandidateObservation, FeatureValue},
    };

    const HOUR_MS: i64 = 3_600_000;

    fn observation(event: usize, target_markout_ms: i64, sample: usize) -> CandidateObservation {
        CandidateObservation {
            sample_id: format!("sample-{event}-{sample}"),
            event_cluster_id: format!("event-{event}"),
            sample_time_ms: target_markout_ms - 600_000 + sample as i64 * 60_000,
            target_markout_ms,
            up_win: event % 2 == 0,
            flat: false,
            values: BTreeMap::from([(
                CandidateFeature::SampleMinute,
                FeatureValue::Category(format!("M{sample}")),
            )]),
        }
    }

    fn requirements() -> CalibrationRequirements {
        CalibrationRequirements {
            min_events: 300,
            min_span_hours: 72,
            min_events_per_session: 50,
        }
    }

    #[test]
    fn calibration_stays_provisional_until_event_span_and_session_gates_pass() {
        let observations = (0..100)
            .map(|event| observation(event, event as i64 * 600_000 + 600_000, 0))
            .collect::<Vec<_>>();

        let readiness = evaluate_calibration_readiness(&observations, requirements());

        assert_eq!(readiness.status, CalibrationStatus::Provisional);
        assert!(readiness.blockers.iter().any(|value| value == "events<300"));
        assert!(readiness.blockers.iter().any(|value| value == "span<72h"));
        assert!(
            readiness
                .blockers
                .iter()
                .any(|value| value.starts_with("session:"))
        );
    }

    #[test]
    fn representative_three_session_cohort_becomes_ready() {
        let span_ms = 72 * HOUR_MS;
        let observations = (0..300)
            .map(|event| {
                let target = event as i64 * span_ms / 299;
                observation(event, target, 0)
            })
            .collect::<Vec<_>>();

        let readiness = evaluate_calibration_readiness(&observations, requirements());

        assert_eq!(readiness.status, CalibrationStatus::ReadyToFreeze);
        assert_eq!(readiness.distinct_events, 300);
        assert!(readiness.span_hours >= 72.0);
        assert!(readiness.session_events[&MarketSession::Asia] >= 50);
        assert!(readiness.session_events[&MarketSession::Europe] >= 50);
        assert!(readiness.session_events[&MarketSession::Us] >= 50);
        assert!(readiness.blockers.is_empty());
    }

    #[test]
    fn multiple_snapshots_count_as_one_independent_event() {
        let observations = [0, 3, 5, 8]
            .into_iter()
            .map(|sample| observation(1, 72 * HOUR_MS, sample))
            .collect::<Vec<_>>();

        let readiness = evaluate_calibration_readiness(
            &observations,
            CalibrationRequirements {
                min_events: 2,
                min_span_hours: 0,
                min_events_per_session: 0,
            },
        );

        assert_eq!(readiness.distinct_events, 1);
        assert_eq!(readiness.status, CalibrationStatus::Provisional);
        assert!(readiness.blockers.iter().any(|value| value == "events<2"));
    }
}
