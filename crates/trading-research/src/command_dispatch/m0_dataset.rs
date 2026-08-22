use std::path::PathBuf;

use crate::ten_minute_m0_dataset;

pub struct M0DatasetRequest {
    pub settlement_db: PathBuf,
    pub markouts: PathBuf,
    pub microstructure_samples: PathBuf,
    pub depth_behavior: PathBuf,
    pub depth_delta: PathBuf,
    pub depth_compact_root: PathBuf,
    pub explicit_depth_compact_root: bool,
    pub output_dir: PathBuf,
    pub dataset_id: String,
    pub cutoff_ms: i64,
    pub futures_pair: String,
    pub admission: ten_minute_m0_dataset::M0CoreAdmissionConfigV1,
}

pub fn build_dataset(request: M0DatasetRequest) -> anyhow::Result<()> {
    let snapshot = ten_minute_m0_dataset::load_core_sqlite_snapshot(
        &request.settlement_db,
        request.cutoff_ms,
        &request.admission,
    )?;
    anyhow::ensure!(!snapshot.accepted.is_empty(), "M0 core snapshot is empty");
    let reconciliation = ten_minute_m0_dataset::reconcile_m0_core_with_markouts(
        &snapshot.accepted,
        &request.markouts,
        request.cutoff_ms,
        &request.admission,
    )?;
    anyhow::ensure!(
        reconciliation.conflicts.is_empty(),
        "M0 SQLite/CSV reconciliation has {} conflicts",
        reconciliation.conflicts.len()
    );
    let lower_ms = snapshot
        .accepted
        .first()
        .map(|row| row.sample_time_ms.saturating_sub(120_000))
        .unwrap_or(request.cutoff_ms);
    if request.explicit_depth_compact_root {
        anyhow::ensure!(
            request.depth_compact_root.is_dir(),
            "explicit compact depth root does not exist: {}",
            request.depth_compact_root.display()
        );
    }
    let use_compact_depth = request.depth_compact_root.is_dir();
    let microstructure = if use_compact_depth {
        let range = trading_infra::depth_compact_archive::load_compact_depth_range(
            &request.depth_compact_root,
            &request.futures_pair,
            lower_ms,
            request.cutoff_ms,
        )?;
        println!(
            "[M0盘口源] compact.v1 · 秒={} / {} · 缺失={} · finalized={} · staging={} · 质量={:?}",
            range.coverage.observed_seconds,
            range.coverage.requested_seconds,
            range.coverage.missing_seconds,
            range.coverage.finalized_partitions,
            range.coverage.staging_partitions,
            range.coverage.quality,
        );
        snapshot
            .accepted
            .iter()
            .map(|row| {
                ten_minute_m0_dataset::aggregate_compact_causal_microstructure(row, &range.rows)
            })
            .collect::<anyhow::Result<Vec<_>>>()?
    } else {
        let source = ten_minute_m0_dataset::load_microstructure_source_files(
            &request.depth_delta,
            &request.depth_behavior,
            &request.microstructure_samples,
            lower_ms,
            request.cutoff_ms,
        )?;
        snapshot
            .accepted
            .iter()
            .map(|row| ten_minute_m0_dataset::aggregate_causal_microstructure(row, &source))
            .collect::<anyhow::Result<Vec<_>>>()?
    }
    .into_iter()
    .filter(|row| {
        row.windows.values().any(|window| {
            window.depth_row_count > 0
                || window.behavior_row_count > 0
                || window.state_row_count > 0
        })
    })
    .collect::<Vec<_>>();
    let all_observations = ten_minute_m0_dataset::core_feature_observations(&snapshot.accepted)?;
    let training_len = (all_observations.len() * 60 / 100).max(1);
    let feature_audit = ten_minute_m0_dataset::audit_feature_eligibility(
        &all_observations[..training_len],
        &ten_minute_m0_dataset::M0DatasetQualityConfigV1::default(),
    )?;
    let result = ten_minute_m0_dataset::write_m0_dataset_artifacts(
        &request.output_dir,
        &ten_minute_m0_dataset::M0DatasetArtifactsInputV1 {
            dataset_id: request.dataset_id,
            core_snapshot: snapshot,
            microstructure,
            feature_audit,
            reconciliation,
        },
    )?;
    println!(
        "[M0数据集] 核心={} · 拒绝={} · 增强={} · 对账={} · 输出 {}",
        result.manifest.core_rows,
        result.manifest.rejected_rows,
        result.manifest.microstructure_rows,
        result.manifest.core_rows,
        result.output_dir.display()
    );
    Ok(())
}
