use std::{collections::VecDeque, path::PathBuf};

use crate::{
    app::microstructure_samples::{
        MICROSTRUCTURE_MARKOUT_HEADER, MicrostructureMarkoutRow,
        MicrostructureSampleCollector as LiveCollector, PendingMicrostructureMarkout,
        microstructure_markout_fields,
    },
    config::Config,
    liquidity::service::contracts::LiquidityApiSnapshotV1,
};

pub(super) struct MicrostructureSampleCollector {
    live: LiveCollector,
    kernel: crate::settlement::SettlementKernel,
    pending: VecDeque<PendingMicrostructureMarkout>,
    pending_path: PathBuf,
    markout_path: PathBuf,
    horizons: Vec<u64>,
    max_lag_ms: i64,
    slo_dir: PathBuf,
}

impl MicrostructureSampleCollector {
    pub(super) fn new(config: &Config) -> Self {
        let pending_path = PathBuf::from(format!(
            "{}.pending.json",
            config.alert.microstructure_markouts_csv_path
        ));
        let pending = std::fs::read(&pending_path)
            .ok()
            .filter(|raw| !raw.is_empty())
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        let mut horizons = config.microstructure_samples.markout_horizons_secs.clone();
        horizons.sort_unstable();
        horizons.dedup();
        let store = crate::settlement::SqliteSettlementStore::open(
            &config.settlement.database_path,
            config.settlement.busy_timeout_ms,
        )
        .expect("historical microstructure fixture store");
        Self {
            live: LiveCollector::new(config),
            kernel: crate::settlement::SettlementKernel::new(store),
            pending,
            pending_path,
            markout_path: config.alert.microstructure_markouts_csv_path.clone().into(),
            horizons,
            max_lag_ms: config.microstructure_samples.max_markout_lag_ms.max(0),
            slo_dir: config.slo.artifacts_dir.clone().into(),
        }
    }

    pub(super) fn observe_snapshot(
        &mut self,
        snapshot: &LiquidityApiSnapshotV1,
    ) -> Vec<crate::app::polymarket_context::ResearchSampleRef> {
        self.emit_due(snapshot);
        let refs = self
            .live
            .observe_snapshot_with_kernel(snapshot, &mut self.kernel);
        if let Some(&horizon) = self.horizons.first() {
            for sample_ref in &refs {
                let id = crate::settlement::SettlementId::new(
                    crate::config::SettlementLane::Microstructure,
                    format!("{}:{horizon}", sample_ref.observation_id),
                )
                .expect("historical fixture settlement id");
                if let Ok(Some(task)) = self.kernel.task(&id)
                    && let Ok(sample) = serde_json::from_value(task.payload_json["sample"].clone())
                {
                    self.pending.push_back(sample);
                }
            }
        }
        self.persist_pending();
        refs
    }

    pub(super) fn observe_snapshot_with_kernel(
        &mut self,
        snapshot: &LiquidityApiSnapshotV1,
        kernel: &mut crate::settlement::SettlementKernel,
    ) -> Vec<crate::app::polymarket_context::ResearchSampleRef> {
        self.live.observe_snapshot_with_kernel(snapshot, kernel)
    }

    fn emit_due(&mut self, snapshot: &LiquidityApiSnapshotV1) {
        let now_ms = snapshot.generated_at.timestamp_millis();
        let price = snapshot.snapshot.liquidity_map.current_price;
        let mut dropped = 0_u64;
        for sample in &mut self.pending {
            loop {
                let Some(&horizon) = self.horizons.get(sample.next_horizon_index()) else {
                    break;
                };
                let target_ms = sample
                    .sample_ts_ms()
                    .saturating_add((horizon as i64).saturating_mul(1_000));
                if now_ms < target_ms {
                    break;
                }
                if now_ms.saturating_sub(target_ms) > self.max_lag_ms {
                    sample.advance_horizon();
                    dropped = dropped.saturating_add(1);
                    continue;
                }
                let row =
                    MicrostructureMarkoutRow::from_pending_evidence(sample, price, now_ms, horizon);
                if let Err(error) = trading_infra::storage::managed_csv::append_csv_row(
                    &self.markout_path,
                    MICROSTRUCTURE_MARKOUT_HEADER,
                    &microstructure_markout_fields(&row),
                    trading_infra::storage::managed_csv::CsvHeaderPolicy::RotateDotLegacyOnMismatch,
                ) {
                    Self::record_storage_failure(&self.slo_dir, &error);
                    break;
                }
                sample.advance_horizon();
            }
        }
        self.pending
            .retain(|sample| sample.next_horizon_index() < self.horizons.len());
        if dropped > 0 {
            let _ = crate::slo::append_feed_observation_jsonl(
                &self.slo_dir,
                "microstructure_markout_timeliness",
                crate::slo::FeedObservation::dropped(dropped),
            );
        }
        self.persist_pending();
    }

    fn persist_pending(&self) {
        if self.pending.is_empty() {
            if self.pending_path.exists() {
                let _ = std::fs::remove_file(&self.pending_path);
            }
        } else {
            let _ = trading_infra::storage::atomic_json::write_compact(
                &self.pending_path,
                &self.pending,
            );
        }
    }

    fn record_storage_failure(slo_dir: &std::path::Path, error: &anyhow::Error) {
        let _ = crate::slo::append_feed_observation_jsonl(
            slo_dir,
            "microstructure_storage",
            crate::slo::FeedObservation::dropped(1),
        );
        tracing::warn!("historical microstructure fixture markout failed: {error:#}");
    }
}

impl Drop for MicrostructureSampleCollector {
    fn drop(&mut self) {
        self.persist_pending();
    }
}
