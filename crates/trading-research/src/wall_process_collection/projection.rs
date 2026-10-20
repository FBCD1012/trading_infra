//! Bounded replay. Only the endpoints and validation state of each active wall
//! are retained; completed episodes retain their original deterministic order.
use super::*;
use crate::dynamic_wall_lifecycle::lifecycle_features;

const MAX_IDENTITIES: usize = 16_384;
const MAX_EPISODES: usize = 65_536;
const MAX_STATE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default)]
struct Episode {
    first: Option<LifecyclePoint>,
    last: Option<LifecyclePoint>,
    observations: usize,
    refills: usize,
    clock_error: Option<&'static str>,
    point_error: Option<&'static str>,
    pair_error: Option<&'static str>,
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frames() -> Vec<ProcessFrame> {
        (0..=90)
            .map(|i| {
                let t = 600000 + i * 2000;
                ProcessFrame {
                    received_at_ms: t,
                    generated_at_ms: t - 1,
                    source_run_id: "s".into(),
                    run_id: "r".into(),
                    config_hash: "c".into(),
                    quality_epoch: Some(1),
                    rejection: None,
                    source_evidence: None,
                    walls: (0..3)
                        .map(|j| LifecyclePoint {
                            run_id: "r".into(),
                            config_hash: "c".into(),
                            wall_id: format!("w{j}"),
                            observed_at_ms: t - 1,
                            available_at_ms: Some(t),
                            sequence: i as u64 + 1,
                            bid: j % 2 == 0,
                            inner_price: 99.,
                            outer_price: 99.,
                            mid_price: 100. + i as f64 / 100.,
                            quantity: 10.,
                            peak_quantity: 10.,
                            executed: i as f64 / 3.,
                            cancelled: i as f64 / 7.,
                            refilled: i as f64 / 9.,
                            distance_bps: 5.,
                            healthy: true,
                            attribution_complete: true,
                            visible: true,
                        })
                        .collect(),
                }
            })
            .collect()
    }
    #[test]
    fn streaming_matches_legacy_features_and_validation() {
        for case in 0..19 {
            let mut rows = frames();
            match case {
                1 => rows[90].walls[0].visible = false,
                2 => rows[20].walls[0].attribution_complete = false,
                3 => {
                    rows[20].walls.remove(0);
                }
                4 => rows[20].walls[0].executed = 0.,
                5 => rows[20].walls[0].inner_price = 98.,
                6 => rows[20].walls[0].mid_price = 0.,
                7 => rows[20].walls[0].observed_at_ms -= 3000,
                8 => rows[20].walls[0].observed_at_ms += 3,
                9 => rows[20].walls[0].healthy = false,
                10 => rows[20].quality_epoch = Some(2),
                11 => {
                    rows.remove(20);
                }
                12 => rows[20].generated_at_ms += 3,
                13 => rows[20].rejection = Some("not ready".into()),
                14 => {
                    let w = rows[20].walls[0].clone();
                    rows[20].walls.push(w);
                }
                15 => {
                    rows[20].walls[0].mid_price = 0.;
                    rows[30].walls[0].observed_at_ms -= 3000;
                }
                16 => {
                    rows.remove(0);
                    rows.remove(0);
                }
                17 => {
                    rows[0].walls[0].wall_id = "".into();
                }
                18 => rows[20].walls[0].observed_at_ms = i64::MIN,
                _ => {}
            }
            let expected = project_process(&rows, 600000, 780000);
            let mut streamed = Projector::new(600000);
            for row in rows {
                streamed.push(row);
            }
            let actual = streamed.finish();
            match (expected, actual) {
                (Ok(a), Ok(b)) => assert_eq!(
                    serde_json::to_value(a).unwrap(),
                    serde_json::to_value(b).unwrap(),
                    "case {case}"
                ),
                (Err(a), Err(b)) => assert_eq!(a.to_string(), b.to_string(), "case {case}"),
                (a, b) => panic!("case {case}: legacy {a:?}, streamed {b:?}"),
            }
        }
    }

    #[test]
    fn inactive_wall_storage_does_not_keep_the_large_ingress_allocation() {
        let root = std::env::temp_dir().join(format!(
            "process-capacity-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let mut frame = frames().remove(0);
        let mut inactive = frame.walls[0].clone();
        inactive.visible = false;
        inactive.wall_id = "retired".into();
        let active = frame.walls[0].clone();
        frame.walls = vec![inactive; 8192];
        frame.walls[0] = active;
        let mut store = ProcessStore::open(&root, 599999, 0).unwrap();
        store.ingest(vec![frame], false, 600000).unwrap();
        assert_eq!(store.frames[0].walls.len(), 1);
        assert!(
            store.frames[0].walls.capacity() <= 4,
            "retained inactive allocation"
        );
    }
}
impl Episode {
    fn push(&mut self, point: LifecyclePoint) {
        let a = self.first.as_ref().unwrap_or(&point);
        let available = point.available_at_ms.unwrap_or(0);
        if self.clock_error.is_none() {
            self.clock_error = if point.available_at_ms.is_none() {
                Some("LIFECYCLE_AVAILABILITY_UNKNOWN")
            } else if point.observed_at_ms <= 0
                || available < point.observed_at_ms
                || available - point.observed_at_ms > MAX_GAP
            {
                Some("LIFECYCLE_CLOCK")
            } else {
                None
            };
        }
        if self.point_error.is_none() {
            self.point_error = if self.last.as_ref().is_some_and(|p| !p.visible)
                || !point.healthy
                || !point.attribution_complete
            {
                Some("LIFECYCLE_INCOMPLETE")
            } else if point.run_id.is_empty()
                || point.wall_id.is_empty()
                || point.config_hash.is_empty()
                || point.run_id != a.run_id
                || point.config_hash != a.config_hash
                || point.wall_id != a.wall_id
                || point.bid != a.bid
                || point.inner_price.to_bits() != a.inner_price.to_bits()
                || point.outer_price.to_bits() != a.outer_price.to_bits()
            {
                Some("LIFECYCLE_IDENTITY_CHANGED")
            } else if ![
                point.inner_price,
                point.outer_price,
                point.mid_price,
                point.peak_quantity,
            ]
            .iter()
            .all(|v| v.is_finite() && *v > 0.)
                || ![
                    point.quantity,
                    point.executed,
                    point.cancelled,
                    point.refilled,
                    point.distance_bps,
                ]
                .iter()
                .all(|v| v.is_finite() && *v >= 0.)
            {
                Some("LIFECYCLE_VALUES")
            } else {
                None
            };
        }
        if let Some(previous) = &self.last {
            if self.clock_error.is_none() && self.pair_error.is_none() {
                let dt = available - previous.available_at_ms.unwrap_or(0);
                self.pair_error = if dt <= 0
                    || dt > MAX_GAP
                    || point.observed_at_ms < previous.observed_at_ms
                    || point.observed_at_ms - previous.observed_at_ms > MAX_GAP
                    || point.sequence <= previous.sequence
                {
                    Some("LIFECYCLE_SEQUENCE_GAP")
                } else if point.executed < previous.executed
                    || point.cancelled < previous.cancelled
                    || point.refilled < previous.refilled
                {
                    Some("LIFECYCLE_COUNTER_RESET")
                } else {
                    None
                };
            }
            self.refills += usize::from(point.refilled > previous.refilled);
        }
        self.observations += 1;
        if self.first.is_none() {
            self.first = Some(point.clone());
        }
        self.last = Some(point);
    }
    fn finish(
        &mut self,
        episodes: &mut Vec<LifecycleFeatures>,
        exclusions: &mut BTreeMap<String, usize>,
    ) -> Result<()> {
        let old = std::mem::take(self);
        if old.observations == 0 {
            return Ok(());
        }
        if old.observations == 1 {
            count(exclusions, "INSUFFICIENT_SAME_WALL_HISTORY");
            return Ok(());
        }
        let a = old.first.as_ref().unwrap();
        let b = old.last.as_ref().unwrap();
        // Match legacy validation precedence, including errors discovered early
        // but checked after all point clocks by the batch projector.
        let error = old
            .clock_error
            .or_else(|| {
                (b.available_at_ms.unwrap_or(0) - b.observed_at_ms > MAX_GAP)
                    .then_some("LIFECYCLE_STALE")
            })
            .or(old.point_error)
            .or(old.pair_error);
        if let Some(error) = error {
            count(exclusions, error);
            return Ok(());
        }
        match lifecycle_features(a, b, old.observations, old.refills) {
            Ok(mut features) => {
                ensure!(episodes.len() < MAX_EPISODES, "PROCESS_EPISODE_LIMIT");
                features.protocol = "sampled_terminal_wall_lifecycle_projection.v1".into();
                episodes.push(features);
            }
            Err(e) => count(exclusions, &e.to_string()),
        }
        Ok(())
    }
}

pub(super) struct Projector {
    start: i64,
    first: Option<ProcessFrame>,
    last: Option<ProcessFrame>,
    frames: usize,
    histories: BTreeMap<String, Episode>,
    identity_bytes: usize,
    episodes: Vec<LifecycleFeatures>,
    exclusions: BTreeMap<String, usize>,
    side_excluded: [usize; 2],
    seen: bool,
    error: Option<String>,
}
impl Projector {
    pub(super) fn new(start: i64) -> Self {
        Self {
            start,
            first: None,
            last: None,
            frames: 0,
            histories: BTreeMap::new(),
            identity_bytes: 0,
            episodes: vec![],
            exclusions: BTreeMap::new(),
            side_excluded: [0; 2],
            seen: false,
            error: None,
        }
    }
    pub(super) fn push(&mut self, frame: ProcessFrame) {
        if !(self.start..=self.start + CUT).contains(&frame.received_at_ms) {
            return;
        }
        self.frames += 1;
        // Keep coverage evidence even after a semantic failure, not wall payloads.
        let metadata = ProcessFrame {
            walls: vec![],
            received_at_ms: frame.received_at_ms,
            generated_at_ms: frame.generated_at_ms,
            source_run_id: frame.source_run_id.clone(),
            run_id: frame.run_id.clone(),
            config_hash: frame.config_hash.clone(),
            quality_epoch: frame.quality_epoch,
            rejection: frame.rejection.clone(),
            source_evidence: None,
        };
        if self.error.is_none() {
            if let Err(e) = self.push_validated(&frame) {
                self.error = Some(e.to_string());
            }
        }
        if self.first.is_none() {
            self.first = Some(metadata.clone());
        }
        self.last = Some(metadata);
    }
    fn push_validated(&mut self, frame: &ProcessFrame) -> Result<()> {
        ensure!(self.frames <= MAX_FRAMES, "PROCESS_EVIDENCE_LIMIT");
        self.validate_metadata(frame, true)?;
        self.push_walls(frame)
    }
    fn validate_metadata(&self, frame: &ProcessFrame, require_healthy: bool) -> Result<()> {
        let first = self.first.as_ref().unwrap_or(frame);
        if require_healthy {
            ensure!(
                frame.rejection.is_none(),
                "PROCESS_INPUT_REJECTED:{}",
                frame.rejection.as_deref().unwrap_or("")
            );
        }
        ensure!(
            !frame.source_run_id.is_empty()
                && !frame.run_id.is_empty()
                && !frame.config_hash.is_empty()
                && frame.source_run_id == first.source_run_id
                && frame.run_id == first.run_id
                && frame.config_hash == first.config_hash
                && frame.quality_epoch.is_some()
                && frame.quality_epoch == first.quality_epoch,
            "PROCESS_SOURCE_OR_EPOCH_CHANGED"
        );
        ensure!(
            frame.generated_at_ms > 0
                && frame.generated_at_ms <= frame.received_at_ms
                && frame.received_at_ms - frame.generated_at_ms <= MAX_GAP,
            "PROCESS_FRAME_CLOCK"
        );
        if let Some(old) = &self.last {
            ensure!(
                frame.received_at_ms > old.received_at_ms
                    && frame.received_at_ms - old.received_at_ms <= MAX_GAP
                    && frame.generated_at_ms >= old.generated_at_ms,
                "PROCESS_RECEIPT_GAP_OR_ORDER"
            );
        }
        Ok(())
    }
    fn push_walls(&mut self, frame: &ProcessFrame) -> Result<()> {
        let mut ids = BTreeSet::new();
        for wall in &frame.walls {
            ensure!(
                ids.insert(wall.wall_id.clone()),
                "PROCESS_DUPLICATE_WALL_ID"
            );
            self.seen |= wall.visible;
            ensure!(
                self.histories.contains_key(&wall.wall_id) || self.histories.len() < MAX_IDENTITIES,
                "PROCESS_IDENTITY_LIMIT"
            );
            if !self.histories.contains_key(&wall.wall_id) {
                // Conservative retained endpoint/key allocation estimate. Do
                // not reset on episode splits: the budget bounds the window.
                self.identity_bytes += std::mem::size_of::<Episode>()
                    + 64
                    + 3 * wall.wall_id.len()
                    + 2 * (wall.run_id.len() + wall.config_hash.len());
                ensure!(
                    self.identity_bytes <= MAX_STATE_BYTES,
                    "PROCESS_STATE_BYTE_LIMIT"
                );
            }
            let history = self.histories.entry(wall.wall_id.clone()).or_default();
            let reason = if !wall.visible && history.last.is_none() {
                Some("NOT_VISIBLE")
            } else if !wall.attribution_complete {
                Some("ATTRIBUTION_PENDING")
            } else if !wall.healthy {
                Some("WALL_EVIDENCE_UNHEALTHY")
            } else if wall.available_at_ms != Some(frame.received_at_ms)
                || wall.observed_at_ms > frame.generated_at_ms
                || wall.run_id != frame.run_id
                || wall.config_hash != frame.config_hash
            {
                Some("WALL_IDENTITY_OR_CLOCK")
            } else {
                None
            };
            if let Some(reason) = reason {
                self.side_excluded[usize::from(!wall.bid)] += 1;
                history.finish(&mut self.episodes, &mut self.exclusions)?;
                count(&mut self.exclusions, reason);
                continue;
            }
            if let Some(previous) = &history.last {
                let split = if wall.executed < previous.executed
                    || wall.cancelled < previous.cancelled
                    || wall.refilled < previous.refilled
                {
                    Some("COUNTER_RESET")
                } else if wall.bid != previous.bid
                    || wall.inner_price.to_bits() != previous.inner_price.to_bits()
                    || wall.outer_price.to_bits() != previous.outer_price.to_bits()
                {
                    Some("WALL_REGION_CHANGED")
                } else {
                    None
                };
                if let Some(reason) = split {
                    self.side_excluded[usize::from(!wall.bid)] += 1;
                    history.finish(&mut self.episodes, &mut self.exclusions)?;
                    count(&mut self.exclusions, reason);
                    continue;
                }
            }
            let mut point = wall.clone();
            point.sequence = self.frames as u64;
            history.push(point);
            if !wall.visible {
                history.finish(&mut self.episodes, &mut self.exclusions)?;
            }
        }
        for (id, history) in &mut self.histories {
            if !ids.contains(id) && history.last.is_some() {
                history.finish(&mut self.episodes, &mut self.exclusions)?;
                count(&mut self.exclusions, "WALL_DISAPPEARED_FROM_SNAPSHOT");
            }
        }
        Ok(())
    }
    fn flush_histories(&mut self) -> Result<()> {
        for history in self.histories.values_mut() {
            history.finish(&mut self.episodes, &mut self.exclusions)?;
        }
        Ok(())
    }
    pub(super) fn finish(mut self) -> Result<ProcessFeatures> {
        ensure!(
            self.start > 0 && self.start % WINDOW == 0,
            "PROCESS_WINDOW_CLOCK"
        );
        ensure!(self.frames <= MAX_FRAMES, "PROCESS_EVIDENCE_LIMIT");
        let first = self.first.as_ref().context("PROCESS_NO_RECEIPTS")?;
        let last = self.last.as_ref().unwrap();
        ensure!(
            first.received_at_ms - self.start <= MAX_GAP
                && self.start + CUT - last.received_at_ms <= MAX_GAP,
            "PROCESS_WINDOW_COVERAGE_MISSING"
        );
        if let Some(error) = self.error {
            anyhow::bail!(error);
        }
        for history in self.histories.values_mut() {
            history.finish(&mut self.episodes, &mut self.exclusions)?;
        }
        ensure!(self.seen, "PROCESS_NO_VISIBLE_WALL");
        ensure!(
            !self.episodes.is_empty(),
            "PROCESS_NO_VALID_EPISODE:{:?}",
            self.exclusions
        );
        aggregate(
            self.start,
            first.source_run_id.clone(),
            first.quality_epoch,
            self.episodes,
            self.exclusions,
            self.side_excluded,
            ProjectionAudit::default(),
        )
    }
}

/// V2 projector: a short rejected interval is a causal barrier, never an
/// invitation to join cumulative wall counters across missing evidence.
pub(super) struct SegmentedProjector {
    inner: Projector,
    first_healthy_ms: Option<i64>,
    last_healthy_ms: Option<i64>,
    open_barrier_ms: Option<i64>,
    barrier_count: usize,
    barrier_duration_ms: i64,
    barrier_reasons: BTreeMap<String, usize>,
}

impl SegmentedProjector {
    pub(super) fn new(start: i64) -> Self {
        Self {
            inner: Projector::new(start),
            first_healthy_ms: None,
            last_healthy_ms: None,
            open_barrier_ms: None,
            barrier_count: 0,
            barrier_duration_ms: 0,
            barrier_reasons: BTreeMap::new(),
        }
    }

    pub(super) fn push(&mut self, frame: ProcessFrame) {
        if !(self.inner.start..=self.inner.start + CUT).contains(&frame.received_at_ms) {
            return;
        }
        self.inner.frames += 1;
        let metadata = ProcessFrame {
            walls: vec![],
            received_at_ms: frame.received_at_ms,
            generated_at_ms: frame.generated_at_ms,
            source_run_id: frame.source_run_id.clone(),
            run_id: frame.run_id.clone(),
            config_hash: frame.config_hash.clone(),
            quality_epoch: frame.quality_epoch,
            rejection: frame.rejection.clone(),
            source_evidence: None,
        };
        if self.inner.error.is_none() {
            if let Err(error) = self.push_validated(&frame) {
                self.inner.error = Some(error.to_string());
            }
        }
        if self.inner.first.is_none() {
            self.inner.first = Some(metadata.clone());
        }
        self.inner.last = Some(metadata);
    }

    fn push_validated(&mut self, frame: &ProcessFrame) -> Result<()> {
        ensure!(self.inner.frames <= MAX_FRAMES, "PROCESS_EVIDENCE_LIMIT");
        self.inner.validate_metadata(frame, false)?;
        if let Some(reason) = frame.rejection.as_deref() {
            if self.open_barrier_ms.is_none() {
                self.inner.flush_histories()?;
                self.open_barrier_ms = Some(frame.received_at_ms);
                self.barrier_count += 1;
            }
            count(&mut self.barrier_reasons, reason);
            return Ok(());
        }
        if let Some(start) = self.open_barrier_ms.take() {
            let duration = frame.received_at_ms - start;
            ensure!(
                (0..=MAX_GAP).contains(&duration),
                "PROCESS_INPUT_BARRIER_TOO_LONG"
            );
            ensure!(
                self.barrier_duration_ms + duration <= MAX_GAP,
                "PROCESS_INPUT_BARRIER_BUDGET"
            );
            self.barrier_duration_ms += duration;
        }
        self.first_healthy_ms.get_or_insert(frame.received_at_ms);
        self.last_healthy_ms = Some(frame.received_at_ms);
        self.inner.push_walls(frame)
    }

    pub(super) fn finish(mut self) -> Result<ProcessFeatures> {
        ensure!(
            self.inner.start > 0 && self.inner.start % WINDOW == 0,
            "PROCESS_WINDOW_CLOCK"
        );
        ensure!(self.inner.frames <= MAX_FRAMES, "PROCESS_EVIDENCE_LIMIT");
        let source_run_id = self
            .inner
            .first
            .as_ref()
            .context("PROCESS_NO_RECEIPTS")?
            .source_run_id
            .clone();
        let first_healthy = self
            .first_healthy_ms
            .context("PROCESS_WINDOW_COVERAGE_MISSING")?;
        let last_healthy = self
            .last_healthy_ms
            .context("PROCESS_WINDOW_COVERAGE_MISSING")?;
        if let Some(error) = self.inner.error {
            anyhow::bail!(error);
        }
        ensure!(
            first_healthy - self.inner.start <= MAX_GAP
                && self.inner.start + CUT - last_healthy <= MAX_GAP,
            "PROCESS_WINDOW_COVERAGE_MISSING"
        );
        ensure!(self.open_barrier_ms.is_none(), "PROCESS_INPUT_BARRIER_OPEN");
        self.inner.flush_histories()?;
        ensure!(self.inner.seen, "PROCESS_NO_VISIBLE_WALL");
        ensure!(
            !self.inner.episodes.is_empty(),
            "PROCESS_NO_VALID_EPISODE:{:?}",
            self.inner.exclusions
        );
        aggregate(
            self.inner.start,
            source_run_id,
            self.inner
                .first
                .as_ref()
                .and_then(|frame| frame.quality_epoch),
            self.inner.episodes,
            self.inner.exclusions,
            self.inner.side_excluded,
            ProjectionAudit {
                protocol: Some(PROJECTION_PROTOCOL_V2.into()),
                barrier_count: self.barrier_count,
                barrier_duration_ms: self.barrier_duration_ms,
                barrier_reasons: self.barrier_reasons,
            },
        )
    }
}
