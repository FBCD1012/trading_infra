use super::*;

pub(super) fn flush_probability_rows(
    output_path: &std::path::Path,
    pending_rows: &mut Vec<Vec<String>>,
) -> anyhow::Result<()> {
    if pending_rows.is_empty() {
        return Ok(());
    }
    append_csv_rows(
        output_path,
        ProbabilityTapeRow::HEADER,
        pending_rows,
        CsvHeaderPolicy::RotateDotLegacyOnMismatch,
    )
    .with_context(|| format!("failed to write Polymarket tape {}", output_path.display()))?;
    pending_rows.clear();
    Ok(())
}

pub(super) fn write_latest_snapshot(
    path: &std::path::Path,
    snapshot: &LatestQuoteSnapshotV1,
) -> anyhow::Result<()> {
    trading_infra::storage::atomic_json::write_compact(path, snapshot).with_context(|| {
        format!(
            "failed to publish Polymarket latest snapshot {}",
            path.display()
        )
    })
}

pub(super) fn write_resolved_assets(
    path: &std::path::Path,
    assets: &[PolymarketAssetConfig],
    generated_at_ms: i64,
) -> anyhow::Result<()> {
    let snapshot = ResolvedAssetsSnapshotV1 {
        schema_version: "polymarket.assets.v1".into(),
        generated_at_ms,
        assets: assets.to_vec(),
    };
    trading_infra::storage::atomic_json::write_compact(path, &snapshot).with_context(|| {
        format!(
            "failed to publish Polymarket resolved assets {}",
            path.display()
        )
    })
}
