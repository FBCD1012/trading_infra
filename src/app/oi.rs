use chrono::{TimeZone, Utc};
use tracing::{info, warn};

use super::App;
use crate::{
    open_interest::{OiRefreshOutcome, OpenInterestSnapshotV1, format_oi_age},
    types::OiPoint,
};

impl App {
    pub(super) fn handle_open_interest_refresh_outcome(&mut self, outcome: OiRefreshOutcome) {
        if let Some(point) = outcome.point {
            self.health.oi_last_update = Utc.timestamp_millis_opt(point.ts).single();
            self.oi_points.push(point);
            if outcome.attempts > 1 {
                info!(
                    "open interest refresh recovered after {} attempts",
                    outcome.attempts
                );
            }
            return;
        }

        warn!(
            "open interest refresh failed after {} attempts; oi_age={}: {}",
            outcome.attempts,
            format_oi_age(self.health.oi_last_update, Utc::now()),
            outcome
                .error
                .unwrap_or_else(|| "unknown open interest refresh error".to_string())
        );
    }

    pub(super) fn handle_shared_open_interest(&mut self, snapshot: &OpenInterestSnapshotV1) {
        let (Some(value), Some(observed_at)) = (snapshot.value, snapshot.observed_at) else {
            return;
        };
        let point = OiPoint {
            ts: observed_at.timestamp_millis(),
            open_interest: value,
        };
        if self
            .oi_points
            .last()
            .is_some_and(|latest| point.ts <= latest.ts)
        {
            return;
        }
        self.health.oi_last_update = Some(observed_at);
        self.oi_points.push(point);
    }
}
