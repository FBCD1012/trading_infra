use std::{cmp::Ordering, collections::BTreeMap, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};

use crate::{
    alpha::{AlphaCandidate, AlphaRuleId},
    config::AlphaRuleStage,
    types::MarketDirection,
};

pub const ALPHA_WINDOW_MS: i64 = 10 * 60_000;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AlphaTriggerRelation {
    Single,
    Confluence,
    Conflict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AlphaTriggerKey {
    pub rule_id: AlphaRuleId,
    pub direction: MarketDirection,
}

impl AlphaTriggerKey {
    pub fn new(rule_id: AlphaRuleId, direction: MarketDirection) -> Self {
        Self { rule_id, direction }
    }

    fn encoded(self) -> String {
        format!("{}|{}", self.rule_id.label(), direction_key(self.direction))
    }
}

impl PartialOrd for AlphaTriggerKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for AlphaTriggerKey {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.rule_id, direction_rank(self.direction))
            .cmp(&(other.rule_id, direction_rank(other.direction)))
    }
}

impl Serialize for AlphaTriggerKey {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.encoded())
    }
}

impl<'de> Deserialize<'de> for AlphaTriggerKey {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let encoded = String::deserialize(deserializer)?;
        let (rule_id, direction) = encoded
            .split_once('|')
            .ok_or_else(|| D::Error::custom("alpha trigger key must contain '|'"))?;
        let rule_id = AlphaRuleId::from_str(rule_id).map_err(D::Error::custom)?;
        let direction = match direction {
            "long" => MarketDirection::Long,
            "short" => MarketDirection::Short,
            "range" => MarketDirection::Range,
            value => {
                return Err(D::Error::custom(format!(
                    "unknown alpha trigger direction: {value}"
                )));
            }
        };
        Ok(Self::new(rule_id, direction))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StagedAlphaCandidate {
    pub candidate: AlphaCandidate,
    pub stage: AlphaRuleStage,
}

impl StagedAlphaCandidate {
    pub fn new(candidate: AlphaCandidate, stage: AlphaRuleStage) -> Self {
        Self { candidate, stage }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlphaWindowTrigger {
    pub trigger_id: String,
    pub rule_id: AlphaRuleId,
    pub rule_label: String,
    pub stage: AlphaRuleStage,
    pub direction: MarketDirection,
    pub triggered_at_ms: i64,
    pub entry_price: f64,
    pub simultaneous_group_id: String,
    pub initial_candidate: AlphaCandidate,
    #[serde(default)]
    pub latest_candidate: Option<AlphaCandidate>,
    pub raw_match_now: bool,
    pub raw_match_transitions: u32,
    pub raw_blockers_now: Vec<String>,
    pub max_favorable_bps: f64,
    pub max_adverse_bps: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlphaWindowEvent {
    pub event_id: String,
    pub symbol: String,
    pub window_start_ms: i64,
    pub window_end_ms: i64,
    pub last_observed_at_ms: i64,
    pub last_price: f64,
    pub relation: AlphaTriggerRelation,
    pub triggers: BTreeMap<AlphaTriggerKey, AlphaWindowTrigger>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlphaWindowObservation {
    pub event: AlphaWindowEvent,
    pub triggered_now: Vec<AlphaWindowTrigger>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AlphaWindowEventTracker {
    active_events: BTreeMap<String, AlphaWindowEvent>,
}

impl AlphaWindowEventTracker {
    pub fn observe(
        &mut self,
        symbol: &str,
        observed_at_ms: i64,
        price: f64,
        candidates: &[StagedAlphaCandidate],
    ) -> Option<AlphaWindowObservation> {
        let window_start_ms = aligned_window_start_ms(observed_at_ms);
        let window_end_ms = window_start_ms.saturating_add(ALPHA_WINDOW_MS);
        let event_id = alpha_window_event_id(symbol, window_start_ms);
        self.active_events
            .retain(|_, event| event.symbol != symbol || event.window_end_ms > observed_at_ms);

        let has_new_match = candidates
            .iter()
            .any(|candidate| candidate.candidate.matched);
        if !self.active_events.contains_key(&event_id) && !has_new_match {
            return None;
        }

        let event = self
            .active_events
            .entry(event_id.clone())
            .or_insert_with(|| AlphaWindowEvent {
                event_id: event_id.clone(),
                symbol: symbol.to_string(),
                window_start_ms,
                window_end_ms,
                last_observed_at_ms: observed_at_ms,
                last_price: price,
                relation: AlphaTriggerRelation::Single,
                triggers: BTreeMap::new(),
            });
        event.last_observed_at_ms = observed_at_ms;
        event.last_price = price;

        for staged in candidates {
            let candidate = &staged.candidate;
            let key = AlphaTriggerKey::new(candidate.rule_id, candidate.direction);
            if let Some(trigger) = event.triggers.get_mut(&key) {
                if trigger.raw_match_now != candidate.matched {
                    trigger.raw_match_transitions = trigger.raw_match_transitions.saturating_add(1);
                }
                trigger.raw_match_now = candidate.matched;
                trigger.raw_blockers_now = candidate.blockers.clone();
                trigger.latest_candidate = Some(candidate.clone());
            }
        }

        let simultaneous_group_id = format!("{event_id}:{observed_at_ms}");
        let mut triggered_now = Vec::new();
        for staged in candidates
            .iter()
            .filter(|candidate| candidate.candidate.matched)
        {
            let candidate = &staged.candidate;
            let key = AlphaTriggerKey::new(candidate.rule_id, candidate.direction);
            if event.triggers.contains_key(&key) {
                continue;
            }
            let trigger = AlphaWindowTrigger {
                trigger_id: alpha_trigger_id(&event_id, candidate.rule_id, candidate.direction),
                rule_id: candidate.rule_id,
                rule_label: candidate.rule_label.clone(),
                stage: staged.stage,
                direction: candidate.direction,
                triggered_at_ms: observed_at_ms,
                entry_price: price,
                simultaneous_group_id: simultaneous_group_id.clone(),
                initial_candidate: candidate.clone(),
                latest_candidate: Some(candidate.clone()),
                raw_match_now: true,
                raw_match_transitions: 0,
                raw_blockers_now: candidate.blockers.clone(),
                max_favorable_bps: 0.0,
                max_adverse_bps: 0.0,
            };
            event.triggers.insert(key, trigger.clone());
            triggered_now.push(trigger);
        }

        for trigger in event.triggers.values_mut() {
            let excursion_bps = directional_bps(trigger.direction, trigger.entry_price, price);
            trigger.max_favorable_bps = trigger.max_favorable_bps.max(excursion_bps);
            trigger.max_adverse_bps = trigger.max_adverse_bps.min(excursion_bps);
        }
        event.relation = relation_for(event.triggers.values().map(|trigger| trigger.direction));

        Some(AlphaWindowObservation {
            event: event.clone(),
            triggered_now,
        })
    }
}

pub fn aligned_window_start_ms(observed_at_ms: i64) -> i64 {
    observed_at_ms.div_euclid(ALPHA_WINDOW_MS) * ALPHA_WINDOW_MS
}

pub fn aligned_window_end_ms(observed_at_ms: i64) -> i64 {
    aligned_window_start_ms(observed_at_ms).saturating_add(ALPHA_WINDOW_MS)
}

pub fn alpha_window_event_id(symbol: &str, window_start_ms: i64) -> String {
    format!("{symbol}:{window_start_ms}")
}

pub fn alpha_trigger_id(
    event_id: &str,
    rule_id: AlphaRuleId,
    direction: MarketDirection,
) -> String {
    format!(
        "{event_id}:{}",
        AlphaTriggerKey::new(rule_id, direction).encoded()
    )
}

fn relation_for(directions: impl Iterator<Item = MarketDirection>) -> AlphaTriggerRelation {
    let mut directions = directions;
    let Some(first) = directions.next() else {
        return AlphaTriggerRelation::Single;
    };
    let mut count = 1usize;
    let mut conflict = false;
    for direction in directions {
        count += 1;
        conflict |= direction != first;
    }
    if count == 1 {
        AlphaTriggerRelation::Single
    } else if conflict {
        AlphaTriggerRelation::Conflict
    } else {
        AlphaTriggerRelation::Confluence
    }
}

fn directional_bps(direction: MarketDirection, entry_price: f64, current_price: f64) -> f64 {
    if entry_price <= 0.0 || current_price <= 0.0 {
        return 0.0;
    }
    let raw = (current_price / entry_price - 1.0) * 10_000.0;
    match direction {
        MarketDirection::Long => raw,
        MarketDirection::Short => -raw,
        MarketDirection::Range => 0.0,
    }
}

fn direction_rank(direction: MarketDirection) -> u8 {
    match direction {
        MarketDirection::Long => 0,
        MarketDirection::Short => 1,
        MarketDirection::Range => 2,
    }
}

fn direction_key(direction: MarketDirection) -> &'static str {
    match direction {
        MarketDirection::Long => "long",
        MarketDirection::Short => "short",
        MarketDirection::Range => "range",
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        alpha::{AlphaCandidate, AlphaExpectancyGrade, AlphaRuleId},
        config::AlphaRuleStage,
        types::MarketDirection,
    };

    use super::{
        AlphaTriggerKey, AlphaTriggerRelation, AlphaWindowEventTracker, StagedAlphaCandidate,
    };

    fn candidate(
        rule_id: AlphaRuleId,
        direction: MarketDirection,
        matched: bool,
    ) -> StagedAlphaCandidate {
        StagedAlphaCandidate::new(
            AlphaCandidate {
                rule_id,
                rule_label: rule_id.label().to_string(),
                direction,
                matched,
                score: 80,
                expectancy_grade: AlphaExpectancyGrade::B,
                win_rate: 0.55,
                expectancy_r: 0.1,
                min_liquidity_score: 70,
                reasons: vec!["test match".to_string()],
                blockers: if matched {
                    Vec::new()
                } else {
                    vec!["test miss".to_string()]
                },
            },
            AlphaRuleStage::Paper,
        )
    }

    fn matched(rule_id: AlphaRuleId, direction: MarketDirection) -> StagedAlphaCandidate {
        candidate(rule_id, direction, true)
    }

    fn missed(rule_id: AlphaRuleId, direction: MarketDirection) -> StagedAlphaCandidate {
        candidate(rule_id, direction, false)
    }

    #[test]
    fn repeated_raw_matches_create_one_trigger_in_the_same_window() {
        let mut tracker = AlphaWindowEventTracker::default();
        let mut rebound_candidate = matched(AlphaRuleId::MsrRevLong, MarketDirection::Long);
        rebound_candidate.candidate.score = 91;
        rebound_candidate.candidate.reasons = vec!["latest rebound state".to_string()];

        let first = tracker
            .observe(
                "BTCUSDT",
                399_000,
                100.0,
                &[matched(AlphaRuleId::MsrRevLong, MarketDirection::Long)],
            )
            .expect("first match creates an event");
        let miss = tracker
            .observe(
                "BTCUSDT",
                400_000,
                99.0,
                &[missed(AlphaRuleId::MsrRevLong, MarketDirection::Long)],
            )
            .expect("active event remains observable");
        let rebound = tracker
            .observe("BTCUSDT", 401_000, 101.0, &[rebound_candidate])
            .expect("active event remains observable");

        assert_eq!(first.triggered_now.len(), 1);
        assert!(miss.triggered_now.is_empty());
        assert!(rebound.triggered_now.is_empty());
        assert_eq!(rebound.event.triggers.len(), 1);
        let trigger = rebound
            .event
            .triggers
            .get(&AlphaTriggerKey::new(
                AlphaRuleId::MsrRevLong,
                MarketDirection::Long,
            ))
            .expect("MSR trigger remains active");
        assert!(trigger.raw_match_now);
        assert_eq!(trigger.raw_match_transitions, 2);
        assert_eq!(trigger.triggered_at_ms, 399_000);
        assert_eq!(trigger.entry_price, 100.0);
        assert_eq!(trigger.initial_candidate.score, 80);
        assert_eq!(trigger.latest_candidate.as_ref().unwrap().score, 91);
        assert_eq!(
            trigger.latest_candidate.as_ref().unwrap().reasons,
            vec!["latest rebound state".to_string()]
        );
    }

    #[test]
    fn next_aligned_window_allows_a_new_trigger() {
        let mut tracker = AlphaWindowEventTracker::default();
        tracker.observe(
            "BTCUSDT",
            599_000,
            100.0,
            &[matched(AlphaRuleId::MsrRevLong, MarketDirection::Long)],
        );

        let next = tracker
            .observe(
                "BTCUSDT",
                600_000,
                101.0,
                &[matched(AlphaRuleId::MsrRevLong, MarketDirection::Long)],
            )
            .expect("next window creates a new event");

        assert_eq!(next.event.window_start_ms, 600_000);
        assert_eq!(next.event.window_end_ms, 1_200_000);
        assert_eq!(next.triggered_now.len(), 1);
    }

    #[test]
    fn simultaneous_rules_are_all_retained_and_classified() {
        let mut tracker = AlphaWindowEventTracker::default();
        let confluence = tracker
            .observe(
                "BTCUSDT",
                10_000,
                100.0,
                &[
                    matched(AlphaRuleId::MsrRevLong, MarketDirection::Long),
                    matched(AlphaRuleId::R2lHqPbDeep, MarketDirection::Long),
                ],
            )
            .expect("simultaneous matches create an event");

        assert_eq!(confluence.event.triggers.len(), 2);
        assert_eq!(confluence.event.relation, AlphaTriggerRelation::Confluence);
        assert_eq!(
            confluence.triggered_now[0].simultaneous_group_id,
            confluence.triggered_now[1].simultaneous_group_id
        );

        let conflict = tracker
            .observe(
                "BTCUSDT",
                11_000,
                100.5,
                &[matched(
                    AlphaRuleId::S2cShortOiDepthCvd,
                    MarketDirection::Short,
                )],
            )
            .expect("later match joins the parent event");

        assert_eq!(conflict.event.triggers.len(), 3);
        assert_eq!(conflict.event.relation, AlphaTriggerRelation::Conflict);
        assert_eq!(conflict.triggered_now.len(), 1);
        assert_eq!(conflict.triggered_now[0].entry_price, 100.5);
    }

    #[test]
    fn each_trigger_tracks_excursion_from_its_own_entry() {
        let mut tracker = AlphaWindowEventTracker::default();
        tracker.observe(
            "BTCUSDT",
            10_000,
            100.0,
            &[matched(AlphaRuleId::MsrRevLong, MarketDirection::Long)],
        );
        tracker.observe(
            "BTCUSDT",
            11_000,
            110.0,
            &[
                missed(AlphaRuleId::MsrRevLong, MarketDirection::Long),
                matched(AlphaRuleId::S2cShortOiDepthCvd, MarketDirection::Short),
            ],
        );
        let observation = tracker
            .observe(
                "BTCUSDT",
                12_000,
                105.0,
                &[
                    missed(AlphaRuleId::MsrRevLong, MarketDirection::Long),
                    missed(AlphaRuleId::S2cShortOiDepthCvd, MarketDirection::Short),
                ],
            )
            .expect("event stays active");

        let long = observation
            .event
            .triggers
            .get(&AlphaTriggerKey::new(
                AlphaRuleId::MsrRevLong,
                MarketDirection::Long,
            ))
            .expect("long trigger");
        let short = observation
            .event
            .triggers
            .get(&AlphaTriggerKey::new(
                AlphaRuleId::S2cShortOiDepthCvd,
                MarketDirection::Short,
            ))
            .expect("short trigger");

        assert!((long.max_favorable_bps - 1_000.0).abs() < 0.001);
        assert_eq!(long.max_adverse_bps, 0.0);
        assert!((short.max_favorable_bps - 454.545_454).abs() < 0.001);
        assert_eq!(short.max_adverse_bps, 0.0);
    }
}
