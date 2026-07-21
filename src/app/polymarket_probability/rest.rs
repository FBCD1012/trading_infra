use super::*;

impl RestRefreshScheduler {
    pub(super) fn new(config: &crate::config::PolymarketConfig) -> Self {
        let batch_min_size = config.rest_batch_min_size.max(1);
        let batch_max_size = config.rest_batch_max_size.max(batch_min_size);
        Self {
            batch_size: config
                .rest_batch_initial_size
                .clamp(batch_min_size, batch_max_size),
            batch_min_size,
            batch_max_size,
            max_concurrency: config.rest_max_concurrency.max(1),
            active_interval_ms: duration_ms(config.rest_midpoint_interval_ms.max(250)),
            next_interval_ms: duration_ms(config.rest_next_interval_ms.max(250)),
            target_interval_ms: duration_ms(config.rest_target_interval_ms.max(250)),
            ws_fresh_ms: duration_ms(config.rest_ws_fresh_ms.max(1)),
            degraded_latency_ms: config.rest_degraded_latency_ms.max(250),
            recovery_successes: config.rest_recovery_successes.max(1),
            healthy_successes: 0,
            in_flight_batches: 0,
            in_flight: HashSet::new(),
            in_flight_priorities: HashMap::new(),
            next_due_ms: HashMap::new(),
            retry_count: HashMap::new(),
        }
    }

    pub(super) fn plan_batches(
        &mut self,
        assets: &[PolymarketAssetConfig],
        quotes: &HashMap<String, ProbabilityQuote>,
        now_ms: i64,
    ) -> Vec<RestBatchPlan> {
        let available_batches = self.max_concurrency.saturating_sub(self.in_flight_batches);
        if available_batches == 0 {
            return Vec::new();
        }

        let mut eligible = assets
            .iter()
            .filter(|asset| {
                !self.in_flight.contains(&asset.asset_id)
                    && asset
                        .contract_end_time_ms
                        .is_none_or(|end_ms| end_ms > now_ms)
                    && self
                        .next_due_ms
                        .get(&asset.asset_id)
                        .is_none_or(|due_ms| *due_ms <= now_ms)
                    && !quotes.get(&asset.asset_id).is_some_and(|quote| {
                        quote.source == "websocket"
                            && now_ms.saturating_sub(quote.received_at_ms) <= self.ws_fresh_ms
                    })
            })
            .map(|asset| {
                let priority = rest_priority(asset, now_ms);
                let end_ms = asset.contract_end_time_ms.unwrap_or(i64::MAX);
                let interval_ms = self.interval_for(priority);
                (priority, end_ms, asset.asset_id.clone(), interval_ms)
            })
            .collect::<Vec<_>>();
        eligible.sort_by(|left, right| {
            left.0
                .cmp(&right.0)
                .then(left.1.cmp(&right.1))
                .then(left.2.cmp(&right.2))
        });
        let has_eligible_active = eligible
            .iter()
            .any(|(priority, _, _, _)| *priority == RestPriority::ActiveDirectional);
        let has_in_flight_active = self
            .in_flight_priorities
            .values()
            .any(|priority| *priority == RestPriority::ActiveDirectional);
        let has_directional_asset = assets
            .iter()
            .any(|asset| rest_priority(asset, now_ms) != RestPriority::Target);
        let reserve_active_slot = self.max_concurrency > 1
            && has_directional_asset
            && !has_eligible_active
            && !has_in_flight_active;
        let batch_limit = if reserve_active_slot {
            available_batches.saturating_sub(1)
        } else {
            available_batches
        };
        eligible.truncate(batch_limit.saturating_mul(self.batch_size));

        let mut plans = Vec::new();
        let mut group_start = 0;
        while group_start < eligible.len() && plans.len() < batch_limit {
            let priority = eligible[group_start].0;
            let group_end = eligible[group_start..]
                .iter()
                .position(|candidate| candidate.0 != priority)
                .map(|offset| group_start + offset)
                .unwrap_or(eligible.len());
            for chunk in eligible[group_start..group_end].chunks(self.batch_size) {
                if plans.len() >= batch_limit {
                    break;
                }
                let asset_ids = chunk
                    .iter()
                    .map(|(_, _, asset_id, _)| asset_id.clone())
                    .collect::<Vec<_>>();
                for (priority, _, asset_id, interval_ms) in chunk {
                    self.in_flight.insert(asset_id.clone());
                    self.in_flight_priorities
                        .insert(asset_id.clone(), *priority);
                    self.next_due_ms
                        .insert(asset_id.clone(), now_ms.saturating_add(*interval_ms));
                }
                self.in_flight_batches = self.in_flight_batches.saturating_add(1);
                plans.push(RestBatchPlan {
                    asset_ids,
                    requested_at_ms: now_ms,
                });
            }
            group_start = group_end;
        }
        plans
    }

    pub(super) fn mark_success(&mut self, asset_ids: &[String], latency_ms: u64) {
        self.finish_batch(asset_ids);
        for asset_id in asset_ids {
            self.retry_count.remove(asset_id);
        }
        if latency_ms >= self.degraded_latency_ms {
            self.batch_size = (self.batch_size / 2).max(self.batch_min_size);
            self.healthy_successes = 0;
            return;
        }
        self.healthy_successes = self.healthy_successes.saturating_add(1);
        if self.healthy_successes >= self.recovery_successes
            && self.batch_size < self.batch_max_size
        {
            self.batch_size = self.batch_size.saturating_add(1).min(self.batch_max_size);
            self.healthy_successes = 0;
        }
    }

    pub(super) fn mark_failure(&mut self, asset_ids: &[String], now_ms: i64) {
        self.finish_batch(asset_ids);
        self.batch_size = self.batch_min_size;
        self.healthy_successes = 0;
        self.schedule_retry(asset_ids, now_ms);
    }

    pub(super) fn mark_partial(&mut self, requested: &[String], missing: &[String], now_ms: i64) {
        self.finish_batch(requested);
        self.batch_size = self.batch_min_size;
        self.healthy_successes = 0;
        let missing_ids = missing.iter().map(String::as_str).collect::<HashSet<_>>();
        for asset_id in requested {
            if !missing_ids.contains(asset_id.as_str()) {
                self.retry_count.remove(asset_id);
            }
        }
        self.schedule_retry(missing, now_ms);
    }

    pub(super) fn schedule_retry(&mut self, asset_ids: &[String], now_ms: i64) {
        for asset_id in asset_ids {
            let retry_count = self.retry_count.entry(asset_id.clone()).or_default();
            *retry_count = retry_count.saturating_add(1);
            let exponent = retry_count.saturating_sub(1).min(4);
            let backoff_ms = 500_i64.saturating_mul(1_i64 << exponent);
            let jitter_ms = if *retry_count <= 1 {
                0
            } else {
                deterministic_jitter_ms(asset_id, now_ms)
            };
            self.next_due_ms.insert(
                asset_id.clone(),
                now_ms.saturating_add(backoff_ms.min(5_000).saturating_add(jitter_ms)),
            );
        }
    }

    pub(super) fn replace_assets(&mut self, assets: &[PolymarketAssetConfig]) {
        let active_ids = assets
            .iter()
            .map(|asset| asset.asset_id.as_str())
            .collect::<HashSet<_>>();
        self.in_flight
            .retain(|asset_id| active_ids.contains(asset_id.as_str()));
        self.in_flight_priorities
            .retain(|asset_id, _| active_ids.contains(asset_id.as_str()));
        self.next_due_ms
            .retain(|asset_id, _| active_ids.contains(asset_id.as_str()));
        self.retry_count
            .retain(|asset_id, _| active_ids.contains(asset_id.as_str()));
    }

    pub(super) fn finish_batch(&mut self, asset_ids: &[String]) {
        for asset_id in asset_ids {
            self.in_flight.remove(asset_id);
            self.in_flight_priorities.remove(asset_id);
        }
        self.in_flight_batches = self.in_flight_batches.saturating_sub(1);
    }

    pub(super) fn interval_for(&self, priority: RestPriority) -> i64 {
        match priority {
            RestPriority::ActiveDirectional => self.active_interval_ms,
            RestPriority::NextDirectional => self.next_interval_ms,
            RestPriority::Target => self.target_interval_ms,
        }
    }
}

pub(super) fn rest_priority(asset: &PolymarketAssetConfig, now_ms: i64) -> RestPriority {
    let unclassified_manual_asset = asset.contract_kind
        == crate::config::PolymarketContractKind::Unknown
        && asset.target_price.is_none()
        && (asset.supports_direction.is_some()
            || asset.contract_horizon_secs.is_some()
            || (asset.contract_start_time_ms.is_none() && asset.contract_end_time_ms.is_none()));
    if asset.contract_kind == crate::config::PolymarketContractKind::Directional
        || unclassified_manual_asset
    {
        let started = asset
            .contract_start_time_ms
            .is_none_or(|start_ms| start_ms <= now_ms);
        let active = asset
            .contract_end_time_ms
            .is_none_or(|end_ms| end_ms > now_ms);
        if started && active {
            RestPriority::ActiveDirectional
        } else {
            RestPriority::NextDirectional
        }
    } else {
        RestPriority::Target
    }
}

pub(super) fn duration_ms(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

pub(super) fn deterministic_jitter_ms(asset_id: &str, now_ms: i64) -> i64 {
    let hash = asset_id.bytes().fold(now_ms.unsigned_abs(), |state, byte| {
        state.wrapping_mul(31).wrapping_add(u64::from(byte))
    });
    i64::try_from(hash % 250).unwrap_or_default()
}

pub(super) fn handle_rest_batch_result(
    scheduler: &mut RestRefreshScheduler,
    tape: &mut ProbabilityTape,
    batch: RestBatchResult,
) -> anyhow::Result<RestBatchApply> {
    let latency_ms = batch
        .completed_at_ms
        .saturating_sub(batch.request_started_at_ms)
        .try_into()
        .unwrap_or(u64::MAX);
    match batch.result {
        Ok(midpoints) => {
            let requested_asset_count = batch.asset_ids.len();
            let returned_asset_count = midpoints.len();
            let returned_ids = midpoints
                .iter()
                .map(|midpoint| midpoint.asset_id.as_str())
                .collect::<HashSet<_>>();
            let missing_ids = batch
                .asset_ids
                .iter()
                .filter(|asset_id| !returned_ids.contains(asset_id.as_str()))
                .cloned()
                .collect::<Vec<_>>();
            if missing_ids.is_empty() {
                scheduler.mark_success(&batch.asset_ids, latency_ms);
            } else {
                scheduler.mark_partial(&batch.asset_ids, &missing_ids, batch.completed_at_ms);
            }
            let rows = tape.observe_rest_midpoints(
                midpoints,
                batch.request_started_at_ms,
                batch.completed_at_ms,
            );
            Ok(RestBatchApply {
                rows,
                requested_asset_count,
                returned_asset_count,
                missing_asset_count: missing_ids.len(),
                latency_ms,
            })
        }
        Err(error) => {
            scheduler.mark_failure(&batch.asset_ids, batch.completed_at_ms);
            Err(error)
        }
    }
}

pub(super) fn rest_failure_class(error: &anyhow::Error) -> &'static str {
    for cause in error.chain() {
        if let Some(error) = cause.downcast_ref::<reqwest::Error>() {
            if error.is_timeout() {
                return "timeout";
            }
            if error.is_status() {
                return "http_status";
            }
            if error.is_decode() {
                return "decode";
            }
            if error.is_connect() {
                return "connect";
            }
        }
    }
    "other"
}

pub(super) fn p95_rest_latency_ms(latencies: &[u64]) -> u64 {
    if latencies.is_empty() {
        return 0;
    }
    let mut sorted = latencies.to_vec();
    sorted.sort_unstable();
    let rank = sorted.len().saturating_mul(95).div_ceil(100).max(1);
    sorted[rank.saturating_sub(1).min(sorted.len().saturating_sub(1))]
}
