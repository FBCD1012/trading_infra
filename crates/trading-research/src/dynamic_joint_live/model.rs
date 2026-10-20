//! Dispatch immutable enhancement contracts; never reinterpret feature layouts.
use super::{bundle, recorder};
use crate::{
    available_trade_live, fixed_joint_oos::Prediction, live_range_depth::ReceivedRangeDepth,
};
use anyhow::Result;
use serde_json::Value;
use std::path::Path;

pub enum FrozenEnhancement {
    Range(bundle::FrozenDynamic),
    Trade(available_trade_live::FrozenTrade),
}
impl FrozenEnhancement {
    pub fn load(path: &Path) -> Result<Self> {
        let v: Value = serde_json::from_slice(&std::fs::read(path)?)?;
        if v["schema_version"] == available_trade_live::SCHEMA {
            Ok(Self::Trade(available_trade_live::FrozenTrade::load(path)?))
        } else {
            Ok(Self::Range(bundle::FrozenDynamic::load(path)?))
        }
    }
    pub fn identity(&self) -> &str {
        match self {
            Self::Range(m) => &m.identity,
            Self::Trade(m) => &m.identity,
        }
    }
    pub fn frozen_at_ms(&self) -> i64 {
        match self {
            Self::Range(m) => m.frozen_at_ms,
            Self::Trade(m) => m.frozen_at_ms,
        }
    }
    pub fn requires_depth(&self) -> bool {
        matches!(self, Self::Range(_))
    }
    pub fn label(&self) -> &'static str {
        match self {
            Self::Range(_) => bundle::LABEL,
            Self::Trade(_) => available_trade_live::LABEL,
        }
    }
    pub fn schema(&self) -> &'static str {
        match self {
            Self::Range(_) => "joint_full_range_dynamic_oos.v1",
            Self::Trade(_) => available_trade_live::OOS_SCHEMA,
        }
    }
    pub fn feature_protocol(&self) -> &'static str {
        match self {
            Self::Range(_) => bundle::FEATURE_PROTOCOL,
            Self::Trade(_) => available_trade_live::FEATURE_PROTOCOL,
        }
    }
    pub fn prediction_row(
        &self,
        p: &Prediction,
        phases: Result<Vec<ReceivedRangeDepth>>,
        decision: i64,
    ) -> Result<Value> {
        match self {
            Self::Range(m) => recorder::prediction_row(m, p, phases, decision),
            Self::Trade(m) => m.prediction_row(p, decision),
        }
    }
}
