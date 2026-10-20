//! Small research-only state gate around an immutable, previously fitted expert.
use crate::{
    adaptive_near_depth::{
        continuous_feature_names, gate_depth_indices, LOCAL_CONTINUOUS_FEATURE_PROTOCOL,
    },
    available_joint::AvailableModel,
    dynamic_wall_gate::{DynamicGate, GateRow},
    observable_depth_training::{context_names, DatasetRow, ObservableModel},
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub mod collection;
pub mod live;
pub mod research;

pub const PROTOCOL: &str = "continuous_trade_state_gate.v1";
pub const PRIOR_SHA: &str = "10603317ffa17e7c8d284230644c05ee59e5c86b8cc3316639b4e34ce17978f5";
pub(crate) fn digest(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}

pub(crate) struct Prior {
    model: AvailableModel,
    trade: ObservableModel,
    pub identity: String,
    pub cutoff: i64,
}
impl Prior {
    pub fn load(text: &str) -> Result<Self> {
        let v: Value = serde_json::from_str(text)?;
        ensure!(
            v["protocol"] == crate::available_joint::PROTOCOL && v["continuous"].is_null(),
            "STATE_PRIOR_PROTOCOL"
        );
        let p = Self {
            model: serde_json::from_str(text)?,
            trade: serde_json::from_value(v["trade"].clone())?,
            identity: v["trade"]["base_identity"]
                .as_str()
                .context("STATE_BASE_ID")?
                .into(),
            cutoff: v["trade"]["selected_through_ms"]
                .as_i64()
                .context("STATE_PRIOR_CUTOFF")?,
        };
        ensure!(p.trade.is_trade(), "STATE_PRIOR_NOT_TRADE");
        p.model.predict(
            &p.identity,
            (p.cutoff / 600000 + 1) * 600000,
            0.5,
            None,
            None,
        )?;
        Ok(p)
    }
    fn score(&self, start: i64, base: f64, context: Option<&[f64]>) -> Result<Decision> {
        let old = self
            .model
            .predict(&self.identity, start, base, context, None)?;
        let (_, _, expert) = self.trade.predict_with_expert(
            &self.identity,
            start,
            base,
            context.unwrap_or(&[]),
            context.map(|_| &[][..]),
        )?;
        Ok(Decision {
            original: base,
            prior: old.probability,
            expert,
            prior_weight: old.weight,
            weight: old.weight,
            probability: old.probability,
            route: if context.is_none() {
                "ORIGINAL_NO_CONTEXT"
            } else {
                "PRIOR_NO_QUALIFIED_DEPTH"
            }
            .into(),
            gate_inputs: None,
        })
    }
}
fn names(use_depth: bool) -> Vec<String> {
    let mut n = vec![
        "original_probability".into(),
        "frozen_trade_expert_minus_original".into(),
    ];
    if use_depth {
        let d = continuous_feature_names();
        n.extend(gate_depth_indices().map(|i| d[i].clone()));
    }
    n
}
fn features(base: f64, expert: f64, depth: &[f64], use_depth: bool) -> Result<Vec<f64>> {
    ensure!(
        depth.len() == 19 && depth.iter().all(|v| v.is_finite()) && depth[0] > 0.,
        "STATE_DEPTH_CONTRACT"
    );
    let mut x = vec![base, expert - base];
    if use_depth {
        x.extend(gate_depth_indices().map(|i| depth[i]));
    }
    Ok(x)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct StateGateModel {
    pub protocol: String,
    pub feature_protocol: String,
    pub prior_json: String,
    pub prior_sha256: String,
    pub base_identity: String,
    pub selected_through_ms: i64,
    pub use_depth: bool,
    pub feature_names: Vec<String>,
    pub gate: DynamicGate,
    pub actionable: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Decision {
    pub original: f64,
    pub prior: f64,
    pub expert: Option<f64>,
    pub prior_weight: f64,
    pub weight: f64,
    pub probability: f64,
    pub route: String,
    pub gate_inputs: Option<Vec<f64>>,
}

pub fn fit(
    prior: &str,
    rows: &[DatasetRow],
    test_start: i64,
    use_depth: bool,
) -> Result<StateGateModel> {
    let p = Prior::load(prior)?;
    ensure!(
        test_start > p.cutoff && test_start % 600000 == 0,
        "STATE_TEST_BOUNDARY"
    );
    let mut seen = BTreeSet::new();
    let mut train = vec![];
    let mut test = 0;
    for r in rows {
        ensure!(
            r.window_start_ms > p.cutoff
                && r.window_start_ms % 600000 == 0
                && r.target_ms == r.window_start_ms + 600000
                && r.outcome < 2
                && seen.insert(r.window_start_ms)
                && r.context.len() == context_names().len()
                && r.context.iter().all(|x| x.is_finite())
                && r.context[0].to_bits() == r.base.to_bits()
                && r.depth.is_some() != r.depth_rejection.is_some(),
            "STATE_DATASET_ROW"
        );
        let s = p.score(r.window_start_ms, r.base, Some(&r.context))?;
        if let Some(d) = &r.depth {
            let x = features(r.base, s.expert.context("STATE_EXPERT")?, d, use_depth)?;
            if r.target_ms + 2000 < test_start {
                train.push(GateRow {
                    x,
                    base: r.base,
                    expert: s.expert.unwrap(),
                    actual_up: r.outcome == 0,
                });
            } else if r.window_start_ms >= test_start {
                test += 1;
            }
        }
    }
    ensure!(
        train.len() >= 40 && test >= 40,
        "STATE_INSUFFICIENT_STAGES:{}:{test}",
        train.len()
    );
    ensure!(
        train.iter().any(|r| r.actual_up) && train.iter().any(|r| !r.actual_up),
        "STATE_SINGLE_CLASS_FIT"
    );
    Ok(StateGateModel {
        protocol: PROTOCOL.into(),
        feature_protocol: LOCAL_CONTINUOUS_FEATURE_PROTOCOL.into(),
        prior_json: prior.into(),
        prior_sha256: digest(prior.as_bytes()),
        base_identity: p.identity,
        selected_through_ms: test_start - 1,
        use_depth,
        feature_names: names(use_depth),
        gate: DynamicGate::fit(&train, 1, 20, 0.01)?,
        actionable: false,
    })
}
impl StateGateModel {
    pub fn predict(
        &self,
        identity: &str,
        start: i64,
        base: f64,
        context: Option<&[f64]>,
        depth: Option<&[f64]>,
    ) -> Result<Decision> {
        ensure!(
            self.protocol == PROTOCOL
                && self.feature_protocol == LOCAL_CONTINUOUS_FEATURE_PROTOCOL
                && !self.actionable
                && self.feature_names == names(self.use_depth)
                && digest(self.prior_json.as_bytes()) == self.prior_sha256,
            "STATE_MODEL_PROTOCOL_OR_HASH"
        );
        let p = Prior::load(&self.prior_json)?;
        ensure!(
            identity == self.base_identity
                && identity == p.identity
                && self.selected_through_ms >= p.cutoff
                && start > self.selected_through_ms,
            "STATE_MODEL_IDENTITY_OR_CUTOFF"
        );
        self.gate.weight(&vec![0.; self.feature_names.len()])?;
        ensure!(
            context.is_some() || depth.is_none(),
            "STATE_DEPTH_WITHOUT_CONTEXT"
        );
        let mut s = p.score(start, base, context)?;
        if let Some(d) = depth {
            let expert = s.expert.context("STATE_EXPERT")?;
            let x = features(base, expert, d, self.use_depth)?;
            (s.probability, s.weight) = self.gate.blend(base, Some((expert, &x)))?;
            s.route = if self.use_depth {
                "CONTINUOUS_STATE_GATE"
            } else {
                "CONTEXT_ONLY_GATE"
            }
            .into();
            s.gate_inputs = Some(x);
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests;
