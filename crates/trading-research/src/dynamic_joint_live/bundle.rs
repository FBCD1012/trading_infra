use crate::{fixed_joint_oos::FrozenJoint, historical_dynamic_enhancement::FittedFamily};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;
pub const SCHEMA: &str = "joint_full_range_dynamic_frozen.v1";
pub const LABEL: &str = "原联合＋成交/完整范围深度动态增强";
// Audited fold_06 identities. Preserve exact source bytes, not substitutes.
const BASES_SHA: &str = "34caee2b226cd5381b8c8d12ea0eec992c6aeea8ee24920106bd5b9251cc5dcf";
const JOINT_SHA: &str = "a5ec63db487fac6bc811fb12becb0bb2874cb9f1cd3ee8c6ec4230045d37015d";
const FAMILY_SHA: &str = "6c636a3829fa80fe7dede71b3d233213de8826c65514b31a6fd454e631ca8790";
pub const FEATURE_PROTOCOL: &str = "historical_dynamic_103_plus_range12.v1";
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    schema_version: String,
    feature_protocol: String,
    frozen_at_ms: i64,
    target: String,
    branch: String,
    source_parity_verified: bool,
    actionable: bool,
    bases_json: String,
    joint_json: String,
    family_json: String,
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
#[derive(Deserialize)]
struct Bases {
    m2: crate::ten_minute_m2::FrozenM2ProbabilityModel,
    m3: crate::ten_minute_m2::FrozenM2ProbabilityModel,
    path: crate::fixed_joint_model::FrozenPath,
}
#[derive(Deserialize)]
struct Joint {
    model: trading_core::raw_joint_probability::LogisticModel,
    selected_through_ms: i64,
    actionable: bool,
}
pub(crate) fn matching_base(bases_json: &str, joint_json: &str) -> Result<FrozenJoint> {
    let b: Bases = serde_json::from_str(bases_json)?;
    let j: Joint = serde_json::from_str(joint_json)?;
    ensure!(
        !j.actionable && b.m2.protocol_hash == b.m3.protocol_hash,
        "DYNAMIC_BASE_PAIR"
    );
    let base = FrozenJoint {
        schema_version: "matched_direction_path_joint.v1".into(),
        variant_order: vec!["interactive_path".into()],
        models: vec![j.model],
        m2: b.m2,
        m3: b.m3,
        path: b.path,
        fusion_trained_through_ms: j.selected_through_ms,
        calibrated_through_ms: j.selected_through_ms,
        actionable: false,
        release_ready: false,
    };
    base.validate()?;
    Ok(base)
}
pub struct FrozenDynamic {
    pub base: FrozenJoint,
    pub model: FittedFamily,
    pub identity: String,
    pub frozen_at_ms: i64,
}
impl FrozenDynamic {
    pub fn load(path: &Path) -> Result<Self> {
        Self::from_bytes(&std::fs::read(path)?)
    }
    fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let p: Package = serde_json::from_slice(bytes)?;
        ensure!(
            p.schema_version == SCHEMA
                && p.feature_protocol == FEATURE_PROTOCOL
                && p.target == "T0+600000;decision=T0+180000"
                && p.branch == "dynamic_uncalibrated"
                && !p.source_parity_verified
                && !p.actionable
                && p.frozen_at_ms > 1790812800000,
            "DYNAMIC_BUNDLE_PROTOCOL"
        );
        ensure!(
            hash(p.bases_json.as_bytes()) == BASES_SHA
                && hash(p.joint_json.as_bytes()) == JOINT_SHA
                && hash(p.family_json.as_bytes()) == FAMILY_SHA,
            "DYNAMIC_DEPENDENCY_HASH"
        );
        let base = matching_base(&p.bases_json, &p.joint_json)?;
        ensure!(base.cutoff() < p.frozen_at_ms, "DYNAMIC_BUNDLE_CLOCK");
        let model: FittedFamily = serde_json::from_str(&p.family_json)?;
        ensure!(model.family == "trade_range_depth", "DYNAMIC_FAMILY");
        let raw: serde_json::Value = serde_json::from_str(&p.family_json)?;
        crate::joint_microstructure_rebuild::frozen_wall::validate_tree_model(&raw["expert"], 115)?;
        let gate: crate::dynamic_wall_gate::DynamicGate =
            serde_json::from_value(raw["gate"].clone())?;
        gate.weight(&[0.; 12])?;
        Ok(Self {
            base,
            model,
            identity: hash(bytes),
            frozen_at_ms: p.frozen_at_ms,
        })
    }
}
pub fn freeze(base_dir: &Path, family: &Path, output: &Path, now: i64) -> Result<()> {
    let p = Package {
        schema_version: SCHEMA.into(),
        feature_protocol: FEATURE_PROTOCOL.into(),
        frozen_at_ms: now,
        target: "T0+600000;decision=T0+180000".into(),
        branch: "dynamic_uncalibrated".into(),
        source_parity_verified: false,
        actionable: false,
        bases_json: std::fs::read_to_string(base_dir.join("bases.json"))?,
        joint_json: std::fs::read_to_string(base_dir.join("joint.json"))?,
        family_json: std::fs::read_to_string(family)?,
    };
    let bytes = serde_json::to_vec_pretty(&p)?;
    FrozenDynamic::from_bytes(&bytes)?;
    trading_infra::storage::atomic_file::write_bytes(
        output,
        &bytes,
        trading_infra::storage::atomic_file::WritePolicy::RejectExisting,
        trading_infra::storage::atomic_file::Durability::FileSync,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires preserved local historical artifacts; no training/network"]
    fn bundle_pins_actual_base_and_expert_and_never_overwrites() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../");
        let base = root.join("artifacts/research/three_month_current_joint_20261002_v1/fold_06");
        let family=root.join("artifacts/research/historical_dynamic_enhancement_20261005_v2/fold_06/trade_range_depth.json");
        let out = std::env::temp_dir().join(format!("dynamic-bundle-{}.json", std::process::id()));
        freeze(&base, &family, &out, 1791190000000).unwrap();
        let f = FrozenDynamic::load(&out).unwrap();
        assert_eq!(f.base.models.len(), 1);
        assert_eq!(f.model.family, "trade_range_depth");
        assert_eq!(f.frozen_at_ms, 1791190000000);
        assert!(freeze(&base, &family, &out, 1791190000001).is_err());
        let mut v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
        v["family_json"] = serde_json::json!("{}");
        std::fs::write(&out, serde_json::to_vec(&v).unwrap()).unwrap();
        assert!(FrozenDynamic::load(&out).is_err());
        std::fs::remove_file(out).unwrap();
    }
}
