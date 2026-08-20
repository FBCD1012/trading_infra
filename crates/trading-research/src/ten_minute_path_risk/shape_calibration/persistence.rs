use std::{fs, path::Path};

use anyhow::{Context, ensure};
use serde::Serialize;
use trading_infra::storage::atomic_json;

use super::{PATH_SHAPE_CALIBRATION_SCHEMA_VERSION, PathShapeCalibrationOutput};

pub fn persist_path_shape_calibration_atomic(
    output_dir: &Path,
    manifest: &super::super::PathRiskDatasetManifest,
    output: &PathShapeCalibrationOutput,
) -> anyhow::Result<()> {
    ensure!(
        output.schema_version == PATH_SHAPE_CALIBRATION_SCHEMA_VERSION
            && !output.actionable
            && !output.model.actionable,
        "unsupported or actionable Path-Shape calibration output"
    );
    ensure!(
        !output_dir.exists(),
        "Path-Shape calibration output already exists: {}",
        output_dir.display()
    );
    let parent = output_dir.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let file_name = output_dir
        .file_name()
        .and_then(|value| value.to_str())
        .context("Path-Shape calibration output directory name is invalid")?;
    let temporary = parent.join(format!(".{file_name}.tmp-{}", std::process::id()));
    ensure!(
        !temporary.exists(),
        "Path-Shape calibration temporary directory already exists"
    );
    fs::create_dir(&temporary)?;
    let result = (|| {
        let artifact = serde_json::json!({
            "schema_version": &output.schema_version,
            "calibration_id": &output.calibration_id,
            "source_identity_sha256": &output.source_identity_sha256,
            "dataset_cutoff_ms": output.dataset_cutoff_ms,
            "recipe": &output.recipe,
            "final_slice": &output.final_slice,
            "model": &output.model,
            "final_phase_calibrations": &output.final_phase_calibrations,
            "state": output.state,
            "blockers": &output.blockers,
            "actionable": false,
        });
        write_new_calibration_json(&temporary.join("path_shape_calibrated_v1.json"), &artifact)?;
        write_new_calibration_json(&temporary.join("dataset_manifest_v1.json"), manifest)?;
        write_new_calibration_json(&temporary.join("calibration_report_v1.json"), output)?;
        fs::rename(&temporary, output_dir)?;
        anyhow::Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&temporary);
    }
    result
}

fn write_new_calibration_json<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    atomic_json::write_pretty_durable_new(path, value)
        .with_context(|| format!("failed to write {}", path.display()))
}
