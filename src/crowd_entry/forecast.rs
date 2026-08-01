use std::collections::HashMap;

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::crowd_entry::intensity::{IntentAssessment, IntentDisposition};

const WINDOW_MS: i64 = crate::event_contract::SETTLEMENT_HORIZON_SECS as i64 * 1_000;

pub fn window_start_ms(timestamp_ms: i64) -> i64 {
    timestamp_ms.div_euclid(WINDOW_MS) * WINDOW_MS
}

pub fn window_target_ms(signal_ts_ms: i64) -> i64 {
    window_start_ms(signal_ts_ms) + WINDOW_MS
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForecastDirection {
    Long,
    Short,
}

impl ForecastDirection {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Long => "long",
            Self::Short => "short",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForecastState {
    Watching,
    Conflict,
    Registered,
    Settled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoneSource {
    Round,
    HalfRound,
    RangeHigh,
    RangeLow,
    WindowHigh,
    WindowLow,
    VolumePoc,
    VolumeValueHigh,
    VolumeValueLow,
    HighVolumeNode,
}

impl ZoneSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Round => "round",
            Self::HalfRound => "half_round",
            Self::RangeHigh => "range_high",
            Self::RangeLow => "range_low",
            Self::WindowHigh => "window_high",
            Self::WindowLow => "window_low",
            Self::VolumePoc => "volume_poc",
            Self::VolumeValueHigh => "volume_value_high",
            Self::VolumeValueLow => "volume_value_low",
            Self::HighVolumeNode => "high_volume_node",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ZoneBand {
    pub center: f64,
    pub lower: f64,
    pub upper: f64,
    bucket: i64,
    width_units: i64,
}

impl ZoneBand {
    pub fn normalized(center: f64, half_width_bps: f64) -> anyhow::Result<Self> {
        ensure!(center.is_finite() && center > 0.0, "zone center is invalid");
        ensure!(
            half_width_bps.is_finite() && half_width_bps > 0.0 && half_width_bps < 5_000.0,
            "zone half width is invalid"
        );
        let step = (1.0 + half_width_bps * 2.0 / 10_000.0).ln();
        let bucket = (center.ln() / step).round() as i64;
        let normalized_center = ((bucket as f64) * step).exp();
        let half_width_ratio = half_width_bps / 10_000.0;
        let width_units = (half_width_bps * 1_000.0).round() as i64;
        Ok(Self {
            center: normalized_center,
            lower: normalized_center * (1.0 - half_width_ratio),
            upper: normalized_center * (1.0 + half_width_ratio),
            bucket,
            width_units,
        })
    }

    pub fn id_component(self) -> String {
        format!("{}:{}", self.bucket, self.width_units)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ZoneId(String);

impl ZoneId {
    pub fn new(window_start_ms: i64, band: ZoneBand, source: ZoneSource) -> anyhow::Result<Self> {
        ensure!(window_start_ms >= 0, "zone window start is negative");
        Ok(Self(format!(
            "{}:{}:{}",
            window_start_ms,
            source.as_str(),
            band.id_component()
        )))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ForecastId(String);

impl ForecastId {
    pub fn new(zone_id: &ZoneId, direction: ForecastDirection) -> Self {
        Self(format!("{}:{}", zone_id.as_str(), direction.as_str()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntentScores {
    pub long: u8,
    pub short: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ForecastDraft {
    pub forecast_id: ForecastId,
    pub zone_id: ZoneId,
    pub zone: ZoneBand,
    pub sources: Vec<ZoneSource>,
    pub direction: ForecastDirection,
    pub scores: IntentScores,
    pub signal_ts_ms: i64,
    pub window_start_ms: i64,
    pub target_ts_ms: i64,
    pub entry_price: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegisteredForecast {
    pub draft: ForecastDraft,
    pub state: ForecastState,
    pub best_price: f64,
    pub worst_price: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScoreSnapshot {
    pub observed_at_ms: i64,
    pub scores: IntentScores,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ForecastRecord {
    pub state: ForecastState,
    pub latest_draft: ForecastDraft,
    pub latest_scores: IntentScores,
    pub score_history: Vec<ScoreSnapshot>,
    pub registered: Option<RegisteredForecast>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ForecastBookUpdate {
    Watching { forecast_id: ForecastId },
    Conflict { forecast_ids: Vec<ForecastId> },
    Registered(RegisteredForecast),
    PathUpdated { forecast_id: ForecastId },
}

#[derive(Debug, Default)]
pub struct ForecastBook {
    records: HashMap<ForecastId, ForecastRecord>,
    registered_by_zone: HashMap<ZoneId, ForecastId>,
    registration_count: usize,
}

impl ForecastBook {
    pub fn observe(
        &mut self,
        draft: ForecastDraft,
        assessment: &IntentAssessment,
    ) -> ForecastBookUpdate {
        if let Some(forecast_id) = self.registered_by_zone.get(&draft.zone_id).cloned() {
            let direction = observed_direction(assessment);
            let directional = directional_draft(&draft, assessment.scores, direction);
            self.update_registered_from_draft(&forecast_id, directional);
            return ForecastBookUpdate::PathUpdated { forecast_id };
        }
        match assessment.disposition {
            IntentDisposition::Conflict => {
                let mut forecast_ids = Vec::with_capacity(2);
                for direction in [ForecastDirection::Long, ForecastDirection::Short] {
                    let directional = directional_draft(&draft, assessment.scores, direction);
                    let forecast_id = directional.forecast_id.clone();
                    self.upsert_without_registration(directional, ForecastState::Conflict);
                    forecast_ids.push(forecast_id);
                }
                ForecastBookUpdate::Conflict { forecast_ids }
            }
            IntentDisposition::Long | IntentDisposition::Short => {
                let direction = match assessment.disposition {
                    IntentDisposition::Long => ForecastDirection::Long,
                    IntentDisposition::Short => ForecastDirection::Short,
                    IntentDisposition::Conflict | IntentDisposition::None => unreachable!(),
                };
                let directional = directional_draft(&draft, assessment.scores, direction);
                if assessment.registration_eligible {
                    self.register_or_update_path(directional)
                } else {
                    let forecast_id = directional.forecast_id.clone();
                    self.upsert_without_registration(directional, ForecastState::Watching);
                    ForecastBookUpdate::Watching { forecast_id }
                }
            }
            IntentDisposition::None => {
                let direction = if assessment.scores.long >= assessment.scores.short {
                    ForecastDirection::Long
                } else {
                    ForecastDirection::Short
                };
                let directional = directional_draft(&draft, assessment.scores, direction);
                let forecast_id = directional.forecast_id.clone();
                if self
                    .records
                    .get(&forecast_id)
                    .is_some_and(|record| record.registered.is_some())
                {
                    self.update_registered_from_draft(&forecast_id, directional);
                    ForecastBookUpdate::PathUpdated { forecast_id }
                } else {
                    self.upsert_without_registration(directional, ForecastState::Watching);
                    ForecastBookUpdate::Watching { forecast_id }
                }
            }
        }
    }

    pub fn update_path(
        &mut self,
        forecast_id: &ForecastId,
        observed_price: f64,
        scores: IntentScores,
    ) -> bool {
        let Some(record) = self.records.get_mut(forecast_id) else {
            return false;
        };
        record.latest_scores = scores;
        let observed_at_ms = record
            .score_history
            .last()
            .map_or(record.latest_draft.signal_ts_ms, |last| {
                last.observed_at_ms.saturating_add(1)
            });
        record.score_history.push(ScoreSnapshot {
            observed_at_ms,
            scores,
        });
        update_registered_extrema(record, observed_price);
        true
    }

    pub fn get(&self, forecast_id: &ForecastId) -> Option<&ForecastRecord> {
        self.records.get(forecast_id)
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn registration_count(&self) -> usize {
        self.registration_count
    }

    pub fn contains_registered_zone(&self, zone_id: &ZoneId) -> bool {
        self.registered_by_zone.contains_key(zone_id)
    }

    fn register_or_update_path(&mut self, draft: ForecastDraft) -> ForecastBookUpdate {
        let forecast_id = draft.forecast_id.clone();
        if self
            .records
            .get(&forecast_id)
            .is_some_and(|record| record.registered.is_some())
        {
            self.update_registered_from_draft(&forecast_id, draft);
            return ForecastBookUpdate::PathUpdated { forecast_id };
        }

        let registered = RegisteredForecast {
            best_price: draft.entry_price,
            worst_price: draft.entry_price,
            draft: draft.clone(),
            state: ForecastState::Registered,
        };
        let scores = draft.scores;
        let observed_at_ms = draft.signal_ts_ms;
        self.records.insert(
            forecast_id.clone(),
            ForecastRecord {
                state: ForecastState::Registered,
                latest_draft: draft,
                latest_scores: scores,
                score_history: vec![ScoreSnapshot {
                    observed_at_ms,
                    scores,
                }],
                registered: Some(registered.clone()),
            },
        );
        self.registered_by_zone
            .insert(registered.draft.zone_id.clone(), forecast_id);
        self.registration_count += 1;
        ForecastBookUpdate::Registered(registered)
    }

    fn upsert_without_registration(&mut self, draft: ForecastDraft, state: ForecastState) {
        let forecast_id = draft.forecast_id.clone();
        let observed_price = draft.entry_price;
        let snapshot = ScoreSnapshot {
            observed_at_ms: draft.signal_ts_ms,
            scores: draft.scores,
        };
        if let Some(record) = self.records.get_mut(&forecast_id) {
            record.latest_scores = draft.scores;
            record.latest_draft = draft;
            record.score_history.push(snapshot);
            if record.registered.is_none() {
                record.state = state;
            } else {
                update_registered_extrema(record, observed_price);
            }
        } else {
            self.records.insert(
                forecast_id,
                ForecastRecord {
                    state,
                    latest_scores: draft.scores,
                    latest_draft: draft,
                    score_history: vec![snapshot],
                    registered: None,
                },
            );
        }
    }

    fn update_registered_from_draft(
        &mut self,
        forecast_id: &ForecastId,
        mut draft: ForecastDraft,
    ) {
        draft.forecast_id = forecast_id.clone();
        let Some(record) = self.records.get_mut(forecast_id) else {
            return;
        };
        let observed_price = draft.entry_price;
        record.latest_scores = draft.scores;
        record.score_history.push(ScoreSnapshot {
            observed_at_ms: draft.signal_ts_ms,
            scores: draft.scores,
        });
        record.latest_draft = draft;
        update_registered_extrema(record, observed_price);
    }
}

fn observed_direction(assessment: &IntentAssessment) -> ForecastDirection {
    match assessment.disposition {
        IntentDisposition::Long => ForecastDirection::Long,
        IntentDisposition::Short => ForecastDirection::Short,
        IntentDisposition::Conflict | IntentDisposition::None => {
            if assessment.scores.short > assessment.scores.long {
                ForecastDirection::Short
            } else {
                ForecastDirection::Long
            }
        }
    }
}

fn directional_draft(
    source: &ForecastDraft,
    scores: IntentScores,
    direction: ForecastDirection,
) -> ForecastDraft {
    let mut draft = source.clone();
    draft.forecast_id = ForecastId::new(&draft.zone_id, direction);
    draft.direction = direction;
    draft.scores = scores;
    draft
}

fn update_registered_extrema(record: &mut ForecastRecord, observed_price: f64) {
    if !observed_price.is_finite() || observed_price <= 0.0 {
        return;
    }
    let Some(registered) = record.registered.as_mut() else {
        return;
    };
    match registered.draft.direction {
        ForecastDirection::Long => {
            registered.best_price = registered.best_price.max(observed_price);
            registered.worst_price = registered.worst_price.min(observed_price);
        }
        ForecastDirection::Short => {
            registered.best_price = registered.best_price.min(observed_price);
            registered.worst_price = registered.worst_price.max(observed_price);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::crowd_entry::intensity::{INTENSITY_VERSION, IntentAssessment, IntentDisposition};

    use super::{
        ForecastBook, ForecastBookUpdate, ForecastDirection, ForecastDraft, ForecastId,
        ForecastState, IntentScores, ZoneBand, ZoneId, ZoneSource, window_target_ms,
    };

    fn draft(zone_center: f64, long: u8, short: u8, price: f64) -> ForecastDraft {
        let zone = ZoneBand::normalized(zone_center, 5.0).unwrap();
        let window_start_ms = 1_200_000;
        let zone_id = ZoneId::new(window_start_ms, zone, ZoneSource::Round).unwrap();
        ForecastDraft {
            forecast_id: ForecastId::new(&zone_id, ForecastDirection::Long),
            zone_id,
            zone,
            sources: vec![ZoneSource::Round],
            direction: ForecastDirection::Long,
            scores: IntentScores { long, short },
            signal_ts_ms: 1_500_000,
            window_start_ms,
            target_ts_ms: 1_800_000,
            entry_price: price,
        }
    }

    fn assessment(long: u8, short: u8, disposition: IntentDisposition) -> IntentAssessment {
        IntentAssessment {
            intensity_version: INTENSITY_VERSION.to_owned(),
            disposition,
            scores: IntentScores { long, short },
            long_contributions: Vec::new(),
            short_contributions: Vec::new(),
            blockers: Vec::new(),
            registration_eligible: matches!(
                disposition,
                IntentDisposition::Long | IntentDisposition::Short
            ),
        }
    }

    #[test]
    fn target_is_current_wall_clock_window_end() {
        assert_eq!(window_target_ms(1_600_000), 1_800_000);
    }

    #[test]
    fn exact_boundary_targets_the_next_window() {
        assert_eq!(window_target_ms(1_800_000), 2_400_000);
    }

    #[test]
    fn insignificant_price_jitter_keeps_zone_identity() {
        let a = ZoneBand::normalized(68_200.0, 5.0).expect("valid zone");
        let b = ZoneBand::normalized(68_200.2, 5.0).expect("valid zone");

        assert_eq!(a.id_component(), b.id_component());
    }

    #[test]
    fn threshold_chatter_registers_same_forecast_once() {
        let mut book = ForecastBook::default();
        assert!(matches!(
            book.observe(
                draft(100_000.0, 69, 20, 100_000.0),
                &assessment(69, 20, IntentDisposition::None)
            ),
            ForecastBookUpdate::Watching { .. }
        ));
        assert!(matches!(
            book.observe(
                draft(100_000.0, 72, 20, 100_010.0),
                &assessment(72, 20, IntentDisposition::Long)
            ),
            ForecastBookUpdate::Registered(_)
        ));
        assert!(matches!(
            book.observe(
                draft(100_000.0, 68, 20, 99_980.0),
                &assessment(68, 20, IntentDisposition::None)
            ),
            ForecastBookUpdate::PathUpdated { .. }
        ));
        assert!(matches!(
            book.observe(
                draft(100_000.0, 75, 20, 100_040.0),
                &assessment(75, 20, IntentDisposition::Long)
            ),
            ForecastBookUpdate::PathUpdated { .. }
        ));

        assert_eq!(book.registration_count(), 1);
    }

    #[test]
    fn direction_reversal_updates_path_without_second_registration() {
        let mut book = ForecastBook::default();
        let initial = draft(100_000.0, 80, 10, 100_000.0);
        let frozen_id = initial.forecast_id.clone();
        assert!(matches!(
            book.observe(
                initial.clone(),
                &assessment(80, 10, IntentDisposition::Long)
            ),
            ForecastBookUpdate::Registered(_)
        ));

        let mut reversal = draft(100_000.0, 35, 95, 99_950.0);
        reversal.signal_ts_ms += 1_500;
        let update = book.observe(
            reversal,
            &assessment(35, 95, IntentDisposition::Short),
        );

        assert_eq!(
            update,
            ForecastBookUpdate::PathUpdated {
                forecast_id: frozen_id.clone()
            }
        );
        assert_eq!(book.registration_count(), 1);
        assert_eq!(book.len(), 1);
        let record = book.get(&frozen_id).expect("frozen zone record");
        assert_eq!(
            record.registered.as_ref().unwrap().draft.direction,
            ForecastDirection::Long
        );
        assert_eq!(record.latest_draft.direction, ForecastDirection::Short);
    }

    #[test]
    fn distinct_zones_in_same_window_are_both_retained() {
        let mut book = ForecastBook::default();
        book.observe(
            draft(100_000.0, 80, 10, 100_000.0),
            &assessment(80, 10, IntentDisposition::Long),
        );
        book.observe(
            draft(101_000.0, 82, 10, 101_000.0),
            &assessment(82, 10, IntentDisposition::Long),
        );

        assert_eq!(book.registration_count(), 2);
        assert_eq!(book.len(), 2);
    }

    #[test]
    fn opposing_strong_sides_are_retained_as_conflict() {
        let mut book = ForecastBook::default();
        let update = book.observe(
            draft(100_000.0, 78, 76, 100_000.0),
            &assessment(78, 76, IntentDisposition::Conflict),
        );

        let ForecastBookUpdate::Conflict { forecast_ids } = update else {
            panic!("expected conflict state");
        };
        assert_eq!(forecast_ids.len(), 2);
        assert_eq!(book.len(), 2);
        assert_eq!(book.registration_count(), 0);
        assert!(forecast_ids.iter().all(|id| {
            book.get(id)
                .is_some_and(|record| record.state == ForecastState::Conflict)
        }));
    }

    #[test]
    fn registration_freezes_contract_but_path_keeps_updating() {
        let mut book = ForecastBook::default();
        let initial = draft(100_000.0, 80, 10, 100_000.0);
        let id = initial.forecast_id.clone();
        book.observe(
            initial.clone(),
            &assessment(80, 10, IntentDisposition::Long),
        );

        let mut later = draft(100_000.0, 92, 5, 100_150.0);
        later.signal_ts_ms = 1_560_000;
        later.target_ts_ms = 2_400_000;
        book.observe(later, &assessment(92, 5, IntentDisposition::Long));
        book.update_path(
            &id,
            99_850.0,
            IntentScores {
                long: 55,
                short: 35,
            },
        );

        let record = book.get(&id).unwrap();
        let registered = record.registered.as_ref().unwrap();
        assert_eq!(registered.draft, initial);
        assert_eq!(registered.best_price, 100_150.0);
        assert_eq!(registered.worst_price, 99_850.0);
        assert_eq!(
            record.latest_scores,
            IntentScores {
                long: 55,
                short: 35
            }
        );
        assert!(record.score_history.len() >= 3);
        assert_eq!(book.registration_count(), 1);
    }
}
