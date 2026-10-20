//! Independent trade/continuous experts, availability routing, learned gates.
use crate::observable_depth_training::{
    fit_continuous, fit_trade, summarize, DatasetRow, ObservableModel, Prediction,
};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
pub const PROTOCOL: &str = "joint_available_trade_continuous.v1";
#[derive(Clone, Serialize, Deserialize)]
pub struct AvailableModel {
    protocol: String,
    trade: ObservableModel,
    continuous: Option<ObservableModel>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct RoutedPrediction {
    pub probability: f64,
    pub weight: f64,
    pub route: String,
}
impl AvailableModel {
    pub fn predict(
        &self,
        identity: &str,
        start: i64,
        base: f64,
        context: Option<&[f64]>,
        depth: Option<&[f64]>,
    ) -> Result<RoutedPrediction> {
        ensure!(
            self.protocol == PROTOCOL
                && self.trade.is_trade()
                && self.continuous.as_ref().is_none_or(|m| m.is_continuous()),
            "AVAILABLE_MODEL_PROTOCOL"
        );
        // Check identity/cutoff even on exact-original fallback.
        self.trade.predict(identity, start, base, &[], None)?;
        if let Some(m) = &self.continuous {
            m.predict(identity, start, base, &[], None)?;
        }
        let Some(context) = context else {
            ensure!(depth.is_none(), "AVAILABLE_DEPTH_WITHOUT_CONTEXT");
            return Ok(RoutedPrediction {
                probability: base,
                weight: 0.,
                route: "original".into(),
            });
        };
        let (probability, weight, route) = if let (Some(m), Some(d)) = (&self.continuous, depth) {
            let (p, w) = m.predict(identity, start, base, context, Some(d))?;
            (p, w, "continuous")
        } else {
            let (p, w) = self
                .trade
                .predict(identity, start, base, context, Some(&[]))?;
            (p, w, "trade")
        };
        Ok(RoutedPrediction {
            probability,
            weight,
            route: route.into(),
        })
    }
}
pub struct AvailableEvaluation {
    pub model: AvailableModel,
    pub report: Value,
    pub predictions: Vec<Value>,
}
pub fn fit_available(
    rows: &[DatasetRow],
    gate: i64,
    test: i64,
    identity: String,
) -> Result<AvailableEvaluation> {
    let trade = fit_trade(rows, gate, test, identity.clone())?;
    let (continuous, depth_report) = match fit_continuous(rows, gate, test, identity.clone()) {
        Ok(e) => (
            Some(e.model),
            json!({"status":"FITTED","evaluation":e.report}),
        ),
        Err(e) if e.to_string().starts_with("OBSERVABLE_INSUFFICIENT_STAGES") => (
            None,
            json!({"status":"INSUFFICIENT_DATA","reason":e.to_string()}),
        ),
        Err(e) => return Err(e),
    };
    let model = AvailableModel {
        protocol: PROTOCOL.into(),
        trade: trade.model,
        continuous,
    };
    let mut scored = vec![];
    let mut predictions = vec![];
    for r in rows
        .iter()
        .filter(|r| r.window_start_ms >= test && r.outcome < 2)
    {
        let p = model.predict(
            &identity,
            r.window_start_ms,
            r.base,
            Some(&r.context),
            r.depth.as_deref(),
        )?;
        scored.push(Prediction {
            window_start_ms: r.window_start_ms,
            target_ms: r.target_ms,
            actual_up: r.outcome == 0,
            eligible: p.route != "original",
            base: r.base,
            enhanced: p.probability,
            weight: p.weight,
        });
        predictions.push(json!({"window_start_ms":r.window_start_ms,"target_ms":r.target_ms,"actual_up":r.outcome==0,
            "base":r.base,"enhanced":p.probability,"weight":p.weight,"route":p.route,"continuous_available":r.depth.is_some()}));
    }
    let report = json!({"schema_version":PROTOCOL,"trade":{"status":"FITTED","evaluation":trade.report},"continuous":depth_report,
        "all_holdout":summarize(&scored.iter().collect::<Vec<_>>())?,"future_oos":false,"release_ready":false,"actionable":false,
        "routing":"continuous when fitted and present; else trade; else original. No aggregate depth input.",
        "selection":"predeclared settings and source precedence; no holdout tuning"});
    Ok(AvailableEvaluation {
        model,
        report,
        predictions,
    })
}
