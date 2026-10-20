//! Frozen latest chronological trade expert. No training, depth gate or trading.
use crate::{
    available_joint_data::context_from_prediction,
    dynamic_joint_live::bundle::matching_base,
    fixed_joint_oos::{FrozenJoint, Prediction},
    joint_microstructure_rebuild::live_wall_display::decision_metadata,
    observable_depth_training::ObservableModel,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;

pub const SCHEMA: &str = "joint_available_trade_frozen.v1";
pub const OOS_SCHEMA: &str = "joint_available_trade_oos.v1";
pub const FEATURE_PROTOCOL: &str = "joint_available_trade_features.v1";
pub const LABEL: &str = "原联合＋成交动态增强（最新第7轮）";
const BASES_SHA: &str = "34caee2b226cd5381b8c8d12ea0eec992c6aeea8ee24920106bd5b9251cc5dcf";
const JOINT_SHA: &str = "a5ec63db487fac6bc811fb12becb0bb2874cb9f1cd3ee8c6ec4230045d37015d";
const TRADE_SHA: &str = "e192331bd7ad14d7b3607c1ac897d21fa4ba9aff18faa3cabce5ac8aff86970a";
const REPORT_SHA: &str = "1d504d92db343a293ff869e0a2abbc89f7287d56ff1685d949187f97bfc99704";
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    schema_version: String,
    feature_protocol: String,
    target: String,
    frozen_at_ms: i64,
    actionable: bool,
    bases_json: String,
    joint_json: String,
    trade_json: String,
    source_report_json: String,
}
pub struct FrozenTrade {
    pub base: FrozenJoint,
    pub model: ObservableModel,
    pub identity: String,
    pub base_identity: String,
    pub frozen_at_ms: i64,
    gate: Value,
}
impl FrozenTrade {
    pub fn load(path: &Path) -> Result<Self> {
        Self::from_bytes(&std::fs::read(path)?)
    }
    fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let p: Package = serde_json::from_slice(bytes)?;
        ensure!(
            p.schema_version == SCHEMA
                && p.feature_protocol == FEATURE_PROTOCOL
                && p.target == "T0+600000;decision=T0+180000"
                && !p.actionable,
            "TRADE_BUNDLE_PROTOCOL"
        );
        ensure!(
            hash(p.bases_json.as_bytes()) == BASES_SHA
                && hash(p.joint_json.as_bytes()) == JOINT_SHA
                && hash(p.trade_json.as_bytes()) == TRADE_SHA
                && hash(p.source_report_json.as_bytes()) == REPORT_SHA,
            "TRADE_BUNDLE_DEPENDENCY_HASH"
        );
        let base = matching_base(&p.bases_json, &p.joint_json)?;
        let base_identity =
            hash(format!("observable-matching-base.v1:{BASES_SHA}:{JOINT_SHA}").as_bytes());
        let model: ObservableModel = serde_json::from_str(&p.trade_json)?;
        let report: Value = serde_json::from_str(&p.source_report_json)?;
        let metadata: Value = serde_json::from_str(&p.trade_json)?;
        let cutoff = metadata["selected_through_ms"]
            .as_i64()
            .context("TRADE_MODEL_CLOCK")?;
        ensure!(
            model.is_trade()
                && report["fold"] == 6
                && report["base_identity"] == base_identity
                && report["hashes"]["model"] == TRADE_SHA
                && p.frozen_at_ms > cutoff
                && cutoff >= base.cutoff(),
            "TRADE_BUNDLE_CLOCK_OR_BASE"
        );
        let next = p.frozen_at_ms.div_euclid(600000) * 600000 + 600000;
        model.predict(&base_identity, next, 0.5, &[], None)?;
        Ok(Self {
            base,
            model,
            identity: hash(bytes),
            base_identity,
            frozen_at_ms: p.frozen_at_ms,
            gate: metadata["gate"].clone(),
        })
    }
    /// Canonical input from frozen prefix snapshots only. No outcome fields.
    pub fn context(&self, p: &Prediction) -> Result<Vec<f64>> {
        context_from_prediction(&self.base, p)
    }
    pub fn prediction_row(&self, p: &Prediction, decision: i64) -> Result<Value> {
        ensure!(
            p.model_sha256 == self.identity
                && !p.actionable
                && !p.calibrated
                && p.window_start_ms > self.frozen_at_ms
                && p.window_start_ms % 600000 == 0
                && p.target_settlement_ms == p.window_start_ms + 600000
                && (p.window_start_ms + 181000..=p.window_start_ms + 182000).contains(&decision)
                && p.prediction_time_ms <= decision,
            "TRADE_PREDICTION_IDENTITY_OR_CLOCK"
        );
        let context = self.context(p);
        let (probability, weight, expert) = self.model.predict_with_expert(
            &self.base_identity,
            p.window_start_ms,
            p.interactive_probability,
            context.as_deref().unwrap_or(&[]),
            context.as_ref().ok().map(|_| &[][..]),
        )?;
        let route = if context.is_err() {
            "ORIGINAL_TRADE_INPUT_UNAVAILABLE"
        } else if weight == 0. {
            "ORIGINAL_DYNAMIC_GATE_ZERO"
        } else {
            "DYNAMIC_TRADE_ENHANCEMENT"
        };
        let mut row = json!({"schema_version":OOS_SCHEMA,"event_id":p.event_id,
            "model_sha256":self.identity,"base_identity":self.base_identity,"feature_protocol":FEATURE_PROTOCOL,
            "window_start_ms":p.window_start_ms,"target_ms":p.target_settlement_ms,"prediction_time_ms":decision,
            "session_id":p.session_id,"run_id":p.run_id,"source_run_id":p.source_run_id,
            "original":[p.interactive_probability,1.-p.interactive_probability,0.],
            "final":[probability,1.-probability,0.],"expert_probability":expert,"dynamic_weight":weight,
            "route":route,"trade_eligible":context.is_ok(),"input_rejection":context.as_ref().err().map(ToString::to_string),
            "inputs":context.as_ref().ok(),"range_eligible":false,"range_phases":null,
            "range_rejection":"NOT_USED_BY_TRADE_MODEL","source_tier":"live_received_phase_snapshots",
            "source_parity_verified":false,"actionable":false});
        row["input_audit"] = json!({
            "price_bps":{"used_by_model":true,"consumers":["M2 z_remaining","M3 distance_to_strike_bps","Path prefix features"]},
            "range_depth_bps":{"used_by_model":false,"reason":"CONTINUOUS_EXPERT_NOT_FITTED; trade-only frozen candidate"},
            "trade_displacement_path_efficiency":{"used_by_trade_expert":false,"reason":"excluded from cross-source 63-field protocol"}
        });
        let phase = |i: usize, probability: f64| {
            p.phases.get(i).map(|s| json!({"as_of_ms":s.feature_as_of_ms,
                "available_at_ms":s.available_at_ms,"first_trade_id":s.first_trade_id,"last_trade_id":s.last_trade_id,
                "distance_to_strike_bps":s.features.first(),"probability_up":probability,
                "path_input_features":trading_core::raw_path_features::FEATURE_NAMES.iter().zip(&s.features)
                    .map(|(name,value)|(name.to_string(),json!(value))).collect::<serde_json::Map<String,Value>>() }))
        };
        let names = crate::observable_depth_training::context_names();
        let indices = crate::observable_depth_training::trade_context_indices();
        row["decision_flow"] = json!({
            "m2":phase(0,p.p2),"m3":phase(1,p.p3),
            "m2_z_remaining":p.phases.first().and_then(|s|s.features.first()).map(|d| d/(p.m0_volatility_bps*(480f64/600.).sqrt())),
            "m0_volatility_bps":p.m0_volatility_bps,
            "original_joint":{"probability_up":p.interactive_probability,
                "path_feature_names":trading_core::raw_joint_probability::PATH_FIELDS,"path_features":p.path_features,
                "model":"frozen M2/M3 + Path interaction joint"},
            "trade_expert":{"probability_up":expert,"context_indices":indices,
                "names":indices.iter().map(|&i|&names[i]).collect::<Vec<_>>(),
                "values":context.as_ref().ok().map(|x|indices.iter().map(|&i|x[i]).collect::<Vec<_>>())},
            "gate":{"weight":weight,"frozen_rule":self.gate,
                "input_names":["original_probability","expert_minus_original","m3_5s_pressure","m3_15s_pressure","m3_30s_pressure","m3_minus_m2_5s_pressure"],
                "inputs":context.as_ref().ok().zip(expert).map(|(x,e)|vec![p.interactive_probability,e-p.interactive_probability,x[22],x[31],x[40],x[76]])},
            "final":{"probability_up":probability,"formula":"base + learned_weight * (expert - base)","route":route},
            "target_ms":p.target_settlement_ms,"actionable":false
        });
        row["decision"] = decision_metadata(&row);
        Ok(row)
    }
}
pub fn freeze(source: &Path, output: &Path, now: i64) -> Result<()> {
    let p = Package {
        schema_version: SCHEMA.into(),
        feature_protocol: FEATURE_PROTOCOL.into(),
        target: "T0+600000;decision=T0+180000".into(),
        frozen_at_ms: now,
        actionable: false,
        bases_json: std::fs::read_to_string(source.join("bases.json"))?,
        joint_json: std::fs::read_to_string(source.join("joint.json"))?,
        trade_json: std::fs::read_to_string(source.join("model.json"))?,
        source_report_json: std::fs::read_to_string(source.join("report.json"))?,
    };
    let bytes = serde_json::to_vec_pretty(&p)?;
    FrozenTrade::from_bytes(&bytes)?;
    trading_infra::storage::atomic_file::write_bytes(
        output,
        &bytes,
        trading_infra::storage::atomic_file::WritePolicy::RejectExisting,
        trading_infra::storage::atomic_file::Durability::FileSync,
    )
}
