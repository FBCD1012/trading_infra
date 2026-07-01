use chrono::{DateTime, Utc};

use crate::observation::retail_crowding::{
    RetailCrowdingSide, RetailCrowdingSnapshot, RetailPriceZone,
};

const MIN_STABLE_SECONDS: i64 = 20;
const INVALID_AFTER_SECONDS: i64 = 10;
const MIN_SCORE: u32 = 65;
const MIN_SCORE_LEAD: u32 = 12;
const PRICE_BUCKET_SIZE: f64 = 50.0;
const SHOCK_BPS: f64 = 35.0;
const SHOCK_MAX_GAP_SECONDS: i64 = 3;

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(super) enum RetailCrowdingDisplayEvent {
    Stable {
        snapshot: RetailCrowdingSnapshot,
        stable_since: DateTime<Utc>,
    },
    Shock {
        at: DateTime<Utc>,
    },
    Invalid {
        at: DateTime<Utc>,
    },
}

#[derive(Debug, Clone)]
pub(super) struct StableRetailCrowding {
    pub snapshot: RetailCrowdingSnapshot,
    pub since: DateTime<Utc>,
}

#[derive(Debug, Default)]
pub(super) struct RetailCrowdingDisplayTracker {
    candidate_side: Option<RetailCrowdingSide>,
    candidate_since: Option<DateTime<Utc>>,
    unstable_since: Option<DateTime<Utc>>,
    stable: Option<StableRetailCrowding>,
    last_price: Option<f64>,
    last_price_at: Option<DateTime<Utc>>,
    shock_active: bool,
}

impl RetailCrowdingDisplayTracker {
    pub(super) fn observe_silently(
        &mut self,
        snapshot: &RetailCrowdingSnapshot,
        price: f64,
        now: DateTime<Utc>,
    ) {
        let _ = self.observe(snapshot, price, now);
    }

    pub(super) fn observe(
        &mut self,
        snapshot: &RetailCrowdingSnapshot,
        price: f64,
        now: DateTime<Utc>,
    ) -> Option<RetailCrowdingDisplayEvent> {
        let shock = self.is_price_shock(price, now);
        self.last_price = (price > 0.0).then_some(price);
        self.last_price_at = Some(now);
        if shock {
            let should_emit = self.stable.is_some() && !self.shock_active;
            self.candidate_side = None;
            self.candidate_since = None;
            self.unstable_since = None;
            self.stable = None;
            self.shock_active = true;
            return should_emit.then_some(RetailCrowdingDisplayEvent::Shock { at: now });
        }
        self.shock_active = false;

        let Some(side) = qualifying_side(snapshot) else {
            self.candidate_side = None;
            self.candidate_since = None;
            if self.stable.is_some() {
                let unstable_since = *self.unstable_since.get_or_insert(now);
                if now.signed_duration_since(unstable_since)
                    >= chrono::Duration::seconds(INVALID_AFTER_SECONDS)
                {
                    self.stable = None;
                    self.unstable_since = None;
                    return Some(RetailCrowdingDisplayEvent::Invalid { at: now });
                }
            } else {
                self.unstable_since = None;
            }
            return None;
        };

        if self
            .stable
            .as_ref()
            .is_some_and(|stable| stable.snapshot.dominant_side == side)
        {
            self.candidate_side = None;
            self.candidate_since = None;
            self.unstable_since = None;
            let stable = self.stable.as_mut().expect("stable side checked");
            let moved = dominant_zone_bucket_changed(&stable.snapshot, snapshot, side);
            stable.snapshot = snapshot.clone();
            return moved.then(|| RetailCrowdingDisplayEvent::Stable {
                snapshot: stable.snapshot.clone(),
                stable_since: stable.since,
            });
        }

        if self.candidate_side != Some(side) {
            self.candidate_side = Some(side);
            self.candidate_since = Some(now);
            self.unstable_since = self.stable.as_ref().map(|_| now);
            return None;
        }
        let candidate_since = self.candidate_since.unwrap_or(now);
        if self.stable.is_some() {
            let unstable_since = *self.unstable_since.get_or_insert(candidate_since);
            if now.signed_duration_since(unstable_since)
                >= chrono::Duration::seconds(INVALID_AFTER_SECONDS)
            {
                self.stable = None;
                self.unstable_since = None;
                return Some(RetailCrowdingDisplayEvent::Invalid { at: now });
            }
        }
        if now.signed_duration_since(candidate_since)
            < chrono::Duration::seconds(MIN_STABLE_SECONDS)
        {
            return None;
        }

        let stable = StableRetailCrowding {
            snapshot: snapshot.clone(),
            since: candidate_since,
        };
        self.stable = Some(stable.clone());
        self.candidate_side = None;
        self.candidate_since = None;
        self.unstable_since = None;
        Some(RetailCrowdingDisplayEvent::Stable {
            snapshot: stable.snapshot,
            stable_since: stable.since,
        })
    }

    pub(super) fn stable(&self) -> Option<&StableRetailCrowding> {
        self.stable.as_ref()
    }

    fn is_price_shock(&self, price: f64, now: DateTime<Utc>) -> bool {
        let (Some(previous), Some(previous_at)) = (self.last_price, self.last_price_at) else {
            return false;
        };
        if price <= 0.0
            || now.signed_duration_since(previous_at)
                > chrono::Duration::seconds(SHOCK_MAX_GAP_SECONDS)
        {
            return false;
        }
        ((price - previous).abs() / previous * 10_000.0) >= SHOCK_BPS
    }
}

fn qualifying_side(snapshot: &RetailCrowdingSnapshot) -> Option<RetailCrowdingSide> {
    let (leader, follower) = match snapshot.dominant_side {
        RetailCrowdingSide::Long => (snapshot.long.score, snapshot.short.score),
        RetailCrowdingSide::Short => (snapshot.short.score, snapshot.long.score),
        RetailCrowdingSide::Balanced | RetailCrowdingSide::Unknown => return None,
    };
    (leader >= MIN_SCORE && leader.saturating_sub(follower) >= MIN_SCORE_LEAD)
        .then_some(snapshot.dominant_side)
}

fn dominant_zone_bucket_changed(
    previous: &RetailCrowdingSnapshot,
    current: &RetailCrowdingSnapshot,
    side: RetailCrowdingSide,
) -> bool {
    let (previous, current) = match side {
        RetailCrowdingSide::Long => (&previous.long, &current.long),
        RetailCrowdingSide::Short => (&previous.short, &current.short),
        RetailCrowdingSide::Balanced | RetailCrowdingSide::Unknown => return false,
    };
    zone_bucket(previous.entry_zone.as_ref()) != zone_bucket(current.entry_zone.as_ref())
        || zone_bucket(previous.liquidation_zone.as_ref())
            != zone_bucket(current.liquidation_zone.as_ref())
}

fn zone_bucket(zone: Option<&RetailPriceZone>) -> Option<i64> {
    zone.map(|zone| {
        let center = (zone.price_low + zone.price_high) * 0.5;
        (center / PRICE_BUCKET_SIZE).floor() as i64
    })
}
