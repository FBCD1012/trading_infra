use std::path::Path;

use anyhow::{Context, ensure};
use serde::Serialize;
use trading_infra::storage::{atomic_json, directory_publish::publish_new_directory};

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
    publish_new_directory(
        output_dir,
        "Path-Shape calibration",
        "Path-Shape calibration",
        |temporary| {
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
            write_new_calibration_json(
                &temporary.join("path_shape_calibrated_v1.json"),
                &artifact,
            )?;
            write_new_calibration_json(&temporary.join("dataset_manifest_v1.json"), manifest)?;
            write_new_calibration_json(&temporary.join("calibration_report_v1.json"), output)?;
            Ok(())
        },
    )
}

fn write_new_calibration_json<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    atomic_json::write_pretty_durable_new(path, value)
        .with_context(|| format!("failed to write {}", path.display()))
}
