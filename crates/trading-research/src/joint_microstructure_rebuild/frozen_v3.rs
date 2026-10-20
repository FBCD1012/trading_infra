//! Frozen probability-space V3 enhancement. No fitting or execution authority.
use super::{
    candidate_v3::{feature_names, Enhancement, FeatureVector, FEATURE_PROTOCOL},
    frozen_wall::FrozenWall,
};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{fs, path::Path};

pub struct FrozenV3 {
    pub identity: String,
    base_sha: String,
    frozen_at_ms: i64,
    calibrated_through_ms: i64,
    enhancement: Enhancement,
}
impl FrozenV3 {
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = fs::read(path)?;
        use sha2::{Digest, Sha256};
        let identity = format!("{:x}", Sha256::digest(&bytes));
        let p: Value = serde_json::from_slice(&bytes)?;
        let report: Value = serde_json::from_slice(&fs::read(
            path.parent().context("V3_PARENT")?.join("report.json"),
        )?)?;
        let filename = path
            .file_name()
            .and_then(|p| p.to_str())
            .context("V3_FILENAME")?;
        ensure!(
            report["artifact_sha256"][filename] == identity,
            "V3_PACKAGE_CHECKSUM"
        );
        ensure!(
            p["schema_version"] == "joint_v3_probability_enhancement.v1"
                && p["feature_protocol"] == FEATURE_PROTOCOL
                && p["variant"] == "wall"
                && p["actionable"] == false
                && p["release_ready"] == false
                && p["requires_prospective_validation"] == true,
            "V3_PACKAGE_PROTOCOL"
        );
        let base_sha = p["frozen_base_sha256"].as_str().context("V3_BASE_SHA")?;
        let dataset = p["dataset_sha256"].as_str().context("V3_DATASET_SHA")?;
        ensure!(
            [base_sha, dataset]
                .iter()
                .all(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                && report["frozen_base_sha256"] == base_sha
                && report["dataset_sha256"] == dataset,
            "V3_SOURCE_IDENTITY"
        );
        let mut previous = 0;
        for key in [
            "trained_through_ms",
            "selected_through_ms",
            "calibrated_through_ms",
        ] {
            let t = p["selection"][key].as_i64().context("V3_CLOCK")?;
            ensure!(t > 0 && t >= previous, "V3_CLOCK_ORDER");
            previous = t;
        }
        let frozen_at_ms = p["frozen_at_ms"].as_i64().context("V3_FREEZE_CLOCK")?;
        ensure!(frozen_at_ms > previous, "V3_FUTURE_EXPERT");
        let names = feature_names()?;
        ensure!(
            p["enhancement"]["names"] == json!(names)
                && p["selection"]["feature_count"] == names.len()
                && p["selection"]["weight"] == p["enhancement"]["weight"],
            "V3_FEATURE_IDENTITY"
        );
        let enhancement = Enhancement::from_value(p["enhancement"].clone())?;
        Ok(Self {
            identity,
            base_sha: base_sha.into(),
            frozen_at_ms,
            calibrated_through_ms: previous,
            enhancement,
        })
    }
    pub fn predict(
        &self,
        start: i64,
        decision: i64,
        base: f64,
        original_sha: &str,
        features: Option<&FeatureVector>,
    ) -> Result<Value> {
        ensure!(
            start > self.frozen_at_ms && start % 600000 == 0,
            "NOT_FUTURE_OOS_WINDOW"
        );
        let target = start.checked_add(600000).context("CLOCK_OVERFLOW")?;
        ensure!(
            (start + 180000..=start + 182000).contains(&decision),
            "PREDICTION_DEADLINE"
        );
        ensure!(original_sha == self.base_sha, "ORIGINAL_MODEL_IDENTITY");
        let result = self.enhancement.predict(base, features)?;
        Ok(
            json!({"schema_version":"joint_v3_wall_prediction.v1","model_sha256":self.identity,
            "original_sha256":self.base_sha,"feature_protocol":FEATURE_PROTOCOL,
            "window_start_ms":start,"target_ms":target,"prediction_time_ms":decision,
            "original":[base,1.-base,0.],"final":[result,1.-result,0.],
            "route":if features.is_some(){"V3_WALL_ENHANCEMENT"}else{"ORIGINAL_EXPERT_INPUT_UNAVAILABLE"},
            "actionable":false}),
        )
    }
}

/// Old callers and lifecycle remain intact; only artifact and projection dispatch.
pub enum FrozenCandidate {
    Legacy(FrozenWall),
    V3(FrozenV3),
}
impl FrozenCandidate {
    pub fn load(path: &Path) -> Result<Self> {
        let p: Value = serde_json::from_slice(&fs::read(path)?)?;
        if p["schema_version"] == "joint_v3_probability_enhancement.v1" {
            Ok(Self::V3(FrozenV3::load(path)?))
        } else {
            Ok(Self::Legacy(FrozenWall::load(path)?))
        }
    }
    pub fn identity(&self) -> &str {
        match self {
            Self::Legacy(c) => &c.identity,
            Self::V3(c) => &c.identity,
        }
    }
    pub fn original_sha(&self) -> &str {
        match self {
            Self::Legacy(c) => c.original_sha(),
            Self::V3(c) => &c.base_sha,
        }
    }
    pub fn frozen_at_ms(&self) -> i64 {
        match self {
            Self::Legacy(c) => c.frozen_at_ms(),
            Self::V3(c) => c.frozen_at_ms,
        }
    }
    pub fn is_v3(&self) -> bool {
        matches!(self, Self::V3(_))
    }
    pub fn validate_base_cutoff(&self, cutoff: i64) -> Result<()> {
        if let Self::V3(c) = self {
            ensure!(cutoff <= c.calibrated_through_ms, "V3_BASE_CLOCK_IDENTITY");
        }
        Ok(())
    }
    pub fn label(&self) -> &'static str {
        if self.is_v3() {
            "原联合＋V3墙增强"
        } else {
            "原联合＋活跃墙条件增强"
        }
    }
    pub fn evidence_policy(&self) -> &'static str {
        if self.is_v3() {
            "v3_http_pre_cutoff_receipt.v1"
        } else {
            "legacy_wall_with_versioned_candidate_evidence.v4"
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn predict(
        &self,
        start: i64,
        decision: i64,
        base: f64,
        original_sha: &str,
        wall: &Value,
        features: Option<(&[String], &[f64], i64)>,
    ) -> Result<Value> {
        match self {
            Self::Legacy(c) => c.predict(start, decision, base, original_sha, wall, features),
            Self::V3(c) => {
                let features = features.map(|(n, v, _)| FeatureVector {
                    protocol: FEATURE_PROTOCOL.into(),
                    names: n.into(),
                    values: v.into(),
                });
                c.predict(start, decision, base, original_sha, features.as_ref())
            }
        }
    }
}
pub fn expert_used(row: &Value) -> bool {
    matches!(
        row["route"].as_str(),
        Some(
            "ACTIVE_WALL_EXPERT"
                | "V3_WALL_ENHANCEMENT"
                | "DYNAMIC_TRADE_RANGE_ENHANCEMENT"
                | "DYNAMIC_TRADE_ENHANCEMENT"
        )
    )
}
