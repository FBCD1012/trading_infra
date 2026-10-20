//! Separately versioned, exploratory receipt-depth enhancement. No live promotion.
use crate::{
    dynamic_wall_gate::{DynamicGate, GateRow},
    joint_microstructure_rebuild::model::Model,
    observable_depth::{feature_names, FEATURE_PROTOCOL},
};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use trading_core::probability_metrics::{
    binary_log_loss, optional_binary_auc, probability_diagnostics, BinaryForecastObservation,
    ProbabilityMetricPolicy,
};

pub const MODEL_PROTOCOL: &str = "joint_observable_depth_dynamic.v1";
#[derive(Clone, Copy)]
enum InputContract {
    Trade,
    Observable,
    Adaptive,
    Continuous,
}
impl InputContract {
    fn names(self) -> Vec<String> {
        match self {
            Self::Trade => vec![],
            Self::Observable => feature_names(),
            Self::Adaptive => crate::adaptive_near_depth::feature_names(),
            Self::Continuous => crate::adaptive_near_depth::continuous_feature_names(),
        }
    }
    fn protocols(self) -> (&'static str, &'static str) {
        match self {
            Self::Trade => (
                "joint_available_trade_dynamic.v1",
                "joint_available_trade_features.v1",
            ),
            Self::Observable => (MODEL_PROTOCOL, FEATURE_PROTOCOL),
            Self::Adaptive => (
                crate::adaptive_near_depth::MODEL_PROTOCOL,
                crate::adaptive_near_depth::FEATURE_PROTOCOL,
            ),
            Self::Continuous => (
                crate::adaptive_near_depth::CONTINUOUS_MODEL_PROTOCOL,
                crate::adaptive_near_depth::CONTINUOUS_FEATURE_PROTOCOL,
            ),
        }
    }
    fn gate_indices(self) -> Vec<usize> {
        match self {
            Self::Trade => vec![22, 31, 40, 76],
            Self::Observable => (0..feature_names().len()).collect(),
            Self::Adaptive | Self::Continuous => {
                crate::adaptive_near_depth::gate_depth_indices().to_vec()
            }
        }
    }
    fn gate_input(self, base: f64, expert: f64, context: &[f64], depth: &[f64]) -> Vec<f64> {
        let mut x = vec![base, expert - base];
        let facts = if matches!(self, Self::Trade) {
            context
        } else {
            depth
        };
        x.extend(self.gate_indices().into_iter().map(|i| facts[i]));
        x
    }
    fn context_indices(self) -> Vec<usize> {
        if matches!(self, Self::Trade) {
            trade_context_indices()
        } else {
            (0..context_names().len()).collect()
        }
    }
    fn expert_input(self, context: &[f64], depth: &[f64]) -> Vec<f64> {
        let mut x = self
            .context_indices()
            .into_iter()
            .map(|i| context[i])
            .collect::<Vec<_>>();
        x.extend(depth);
        x
    }
}
/// Common across public intrasecond and local second-grid reconstructions:
/// original/Path context, buy/sell notional, count, maximum print, pressure.
/// Displacement/path/efficiency columns have different definitions and are
/// deliberately excluded from the cross-source expert AND its gate.
pub fn trade_context_indices() -> Vec<usize> {
    let mut indices = (0..18).collect::<Vec<_>>();
    for phase in [18, 45, 72] {
        for horizon in [0, 9, 18] {
            indices.extend((0..5).map(|j| phase + horizon + j));
        }
    }
    indices
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DatasetRow {
    pub window_start_ms: i64,
    pub target_ms: i64,
    pub outcome: usize,
    pub base: f64,
    pub context: Vec<f64>,
    pub depth: Option<Vec<f64>>,
    pub depth_rejection: Option<String>,
}
pub fn context_names() -> Vec<String> {
    let mut n = vec![
        "original_probability".into(),
        "m2_probability".into(),
        "m3_probability".into(),
    ];
    n.extend(
        trading_core::raw_joint_probability::PATH_FIELDS
            .iter()
            .map(|s| format!("phase180_{s}")),
    );
    n.extend(
        [
            "up_p50", "up_p80", "up_p95", "down_p50", "down_p80", "down_p95",
        ]
        .map(|s| format!("phase120_{s}")),
    );
    for phase in ["m3", "m2", "m3_minus_m2"] {
        for seconds in [5, 15, 30] {
            for field in [
                "log_buy",
                "log_sell",
                "log_count",
                "log_max_quote",
                "pressure",
                "displacement",
                "path",
                "path_positive",
                "efficiency",
            ] {
                n.push(format!("{phase}_{seconds}s_{field}"));
            }
        }
    }
    n
}
#[derive(Clone, Serialize, Deserialize)]
pub struct ObservableModel {
    protocol: String,
    feature_protocol: String,
    context_names: Vec<String>,
    depth_names: Vec<String>,
    base_identity: String,
    selected_through_ms: i64,
    expert: Model,
    gate: DynamicGate,
}
impl ObservableModel {
    pub fn is_trade(&self) -> bool {
        self.protocol == "joint_available_trade_dynamic.v1"
    }
    pub fn is_continuous(&self) -> bool {
        self.protocol == crate::adaptive_near_depth::CONTINUOUS_MODEL_PROTOCOL
    }
    pub fn is_adaptive(&self) -> bool {
        self.protocol == crate::adaptive_near_depth::MODEL_PROTOCOL
    }
    pub fn predict(
        &self,
        base_identity: &str,
        window_start_ms: i64,
        base: f64,
        context: &[f64],
        depth: Option<&[f64]>,
    ) -> Result<(f64, f64)> {
        self.predict_with_expert(base_identity, window_start_ms, base, context, depth)
            .map(|(p, w, _)| (p, w))
    }
    /// Same frozen arithmetic, with the expert exposed for auditable live output.
    pub fn predict_with_expert(
        &self,
        base_identity: &str,
        window_start_ms: i64,
        base: f64,
        context: &[f64],
        depth: Option<&[f64]>,
    ) -> Result<(f64, f64, Option<f64>)> {
        let contract = if self.is_trade() {
            InputContract::Trade
        } else if self.is_continuous() {
            InputContract::Continuous
        } else if self.is_adaptive() {
            InputContract::Adaptive
        } else {
            InputContract::Observable
        };
        ensure!(
            (self.protocol.as_str(), self.feature_protocol.as_str()) == contract.protocols()
                && self.context_names == context_names()
                && self.depth_names == contract.names(),
            "OBSERVABLE_MODEL_IDENTITY"
        );
        ensure!(
            base_identity == self.base_identity
                && self.base_identity.len() == 64
                && self.base_identity.bytes().all(|b| b.is_ascii_hexdigit())
                && self.selected_through_ms > 0
                && window_start_ms > self.selected_through_ms
                && window_start_ms % 600000 == 0,
            "OBSERVABLE_MODEL_BASE_OR_CUTOFF"
        );
        crate::joint_microstructure_rebuild::frozen_wall::validate_tree_model(
            &serde_json::to_value(&self.expert)?,
            contract.context_indices().len() + self.depth_names.len(),
        )?;
        self.gate
            .weight(&vec![0.; 2 + contract.gate_indices().len()])?;
        ensure!(
            base.is_finite() && (0.0..=1.).contains(&base),
            "OBSERVABLE_BASE_PROBABILITY"
        );
        let Some(depth) = depth else {
            return Ok((base, 0., None));
        };
        ensure!(
            context.len() == self.context_names.len()
                && depth.len() == self.depth_names.len()
                && context.iter().chain(depth).all(|v| v.is_finite())
                && context[0].to_bits() == base.to_bits(),
            "OBSERVABLE_MODEL_INPUT"
        );
        let x = contract.expert_input(context, depth);
        let p = self.expert.predict(&x)?;
        let expert = p[0] / (p[0] + p[1]);
        let g = contract.gate_input(base, expert, context, depth);
        let (p, w) = self.gate.blend(base, Some((expert, &g)))?;
        Ok((p, w, Some(expert)))
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Prediction {
    pub window_start_ms: i64,
    pub target_ms: i64,
    pub actual_up: bool,
    pub eligible: bool,
    pub base: f64,
    pub enhanced: f64,
    pub weight: f64,
}
pub struct Evaluation {
    pub model: ObservableModel,
    pub report: Value,
    pub predictions: Vec<Prediction>,
}

fn metrics(rows: &[&Prediction], enhanced: bool) -> Result<Value> {
    if rows.is_empty() {
        return Ok(json!({"samples":0}));
    }
    let observations = rows
        .iter()
        .map(|r| BinaryForecastObservation {
            event_id: r.window_start_ms.to_string(),
            observation_time_ms: r.window_start_ms + 182000,
            target_time_ms: r.target_ms,
            up_probability: if enhanced { r.enhanced } else { r.base },
            actual_up: r.actual_up,
            weight: 1.,
            strata: BTreeMap::new(),
        })
        .collect::<Vec<_>>();
    let mut v = serde_json::to_value(probability_diagnostics(
        &observations,
        &ProbabilityMetricPolicy::m2_compatible(0.8),
    )?)?;
    v["auc"] = json!(optional_binary_auc(
        &observations
            .iter()
            .map(|o| (o.up_probability, f64::from(o.actual_up)))
            .collect::<Vec<_>>()
    ));
    v["samples"] = json!(rows.len());
    Ok(v)
}
pub(crate) fn summarize(rows: &[&Prediction]) -> Result<Value> {
    let corrected = rows
        .iter()
        .filter(|r| (r.base >= 0.5) != r.actual_up && (r.enhanced >= 0.5) == r.actual_up)
        .count();
    let harmed = rows
        .iter()
        .filter(|r| (r.base >= 0.5) == r.actual_up && (r.enhanced >= 0.5) != r.actual_up)
        .count();
    Ok(
        json!({"base":metrics(rows,false)?,"enhanced":metrics(rows,true)?,"corrected":corrected,"harmed":harmed,
        "changed":rows.iter().filter(|r|r.base.to_bits()!=r.enhanced.to_bits()).count(),
        "eligible":rows.iter().filter(|r|r.eligible).count(),"fallback":rows.iter().filter(|r|!r.eligible).count()}),
    )
}
pub fn fit(
    rows: &[DatasetRow],
    gate_start: i64,
    test_start: i64,
    base_identity: String,
) -> Result<Evaluation> {
    fit_with_contract(
        rows,
        gate_start,
        test_start,
        base_identity,
        InputContract::Observable,
    )
}

pub fn fit_adaptive(
    rows: &[DatasetRow],
    gate_start: i64,
    test_start: i64,
    base_identity: String,
) -> Result<Evaluation> {
    fit_with_contract(
        rows,
        gate_start,
        test_start,
        base_identity,
        InputContract::Adaptive,
    )
}

pub fn fit_continuous(
    rows: &[DatasetRow],
    gate_start: i64,
    test_start: i64,
    base_identity: String,
) -> Result<Evaluation> {
    fit_with_contract(
        rows,
        gate_start,
        test_start,
        base_identity,
        InputContract::Continuous,
    )
}

/// All valid trade contexts participate, regardless of optional depth coverage.
/// Empty depth is an internal adapter for this separately versioned contract,
/// not zero-valued missing order-book evidence.
pub fn fit_trade(
    rows: &[DatasetRow],
    gate_start: i64,
    test_start: i64,
    base_identity: String,
) -> Result<Evaluation> {
    let rows = rows
        .iter()
        .cloned()
        .map(|mut r| {
            r.depth = Some(vec![]);
            r.depth_rejection = None;
            r
        })
        .collect::<Vec<_>>();
    fit_with_contract(
        &rows,
        gate_start,
        test_start,
        base_identity,
        InputContract::Trade,
    )
}

fn fit_with_contract(
    rows: &[DatasetRow],
    gate_start: i64,
    test_start: i64,
    base_identity: String,
    contract: InputContract,
) -> Result<Evaluation> {
    ensure!(
        gate_start < test_start
            && base_identity.len() == 64
            && base_identity.bytes().all(|b| b.is_ascii_hexdigit()),
        "OBSERVABLE_FIT_PROTOCOL"
    );
    let mut seen = BTreeSet::new();
    for r in rows {
        ensure!(
            r.window_start_ms > 0
                && r.window_start_ms % 600000 == 0
                && r.target_ms == r.window_start_ms + 600000
                && r.outcome <= 2
                && seen.insert(r.window_start_ms)
                && r.context.len() == context_names().len()
                && r.context.iter().all(|x| x.is_finite())
                && r.context[0].to_bits() == r.base.to_bits()
                && (0.0..=1.).contains(&r.base)
                && r.depth.is_some() != r.depth_rejection.is_some()
                && r.depth.as_ref().is_none_or(
                    |x| x.len() == contract.names().len() && x.iter().all(|v| v.is_finite())
                ),
            "OBSERVABLE_DATASET_ROW"
        );
    }
    // Purge boundary labels, including the 2s settlement receipt grace.
    let train = rows
        .iter()
        .filter(|r| r.target_ms + 2000 < gate_start && r.outcome < 2 && r.depth.is_some())
        .collect::<Vec<_>>();
    let gate_rows = rows
        .iter()
        .filter(|r| {
            r.window_start_ms >= gate_start
                && r.target_ms + 2000 < test_start
                && r.outcome < 2
                && r.depth.is_some()
        })
        .collect::<Vec<_>>();
    let test = rows
        .iter()
        .filter(|r| r.window_start_ms >= test_start && r.outcome < 2)
        .collect::<Vec<_>>();
    let stage_counts = [
        train.len(),
        gate_rows.len(),
        test.iter().filter(|r| r.depth.is_some()).count(),
    ];
    ensure!(
        stage_counts[0] >= 80 && stage_counts[1] >= 40 && stage_counts[2] >= 40,
        "OBSERVABLE_INSUFFICIENT_STAGES:{stage_counts:?}"
    );
    ensure!(
        [&train, &gate_rows]
            .iter()
            .all(|stage| stage.iter().any(|r| r.outcome == 0)
                && stage.iter().any(|r| r.outcome == 1)),
        "OBSERVABLE_SINGLE_CLASS_FIT"
    );
    let inputs = |r: &DatasetRow| contract.expert_input(&r.context, r.depth.as_ref().unwrap());
    let expert = Model::fit(
        &train.iter().map(|r| inputs(r)).collect::<Vec<_>>(),
        &train.iter().map(|r| r.outcome).collect::<Vec<_>>(),
        2,
        40,
        30,
    )?;
    let gates = gate_rows
        .iter()
        .map(|r| -> Result<_> {
            let p = expert.predict(&inputs(r))?;
            let p = p[0] / (p[0] + p[1]);
            let x = contract.gate_input(r.base, p, &r.context, r.depth.as_ref().unwrap());
            Ok(GateRow {
                x,
                base: r.base,
                expert: p,
                actual_up: r.outcome == 0,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let model = ObservableModel {
        protocol: contract.protocols().0.into(),
        feature_protocol: contract.protocols().1.into(),
        context_names: context_names(),
        depth_names: contract.names(),
        base_identity,
        selected_through_ms: test_start - 1,
        expert,
        gate: DynamicGate::fit(&gates, 1, 20, 0.01)?,
    };
    let predictions = test
        .iter()
        .map(|r| -> Result<_> {
            let (enhanced, weight) = model.predict(
                &model.base_identity,
                r.window_start_ms,
                r.base,
                &r.context,
                r.depth.as_deref(),
            )?;
            Ok(Prediction {
                window_start_ms: r.window_start_ms,
                target_ms: r.target_ms,
                actual_up: r.outcome == 0,
                eligible: r.depth.is_some(),
                base: r.base,
                enhanced,
                weight,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut days = BTreeMap::<String, Vec<&Prediction>>::new();
    for r in &predictions {
        days.entry(
            chrono::DateTime::from_timestamp_millis(r.window_start_ms)
                .unwrap()
                .format("%Y-%m-%d")
                .to_string(),
        )
        .or_default()
        .push(r);
    }
    let daily = days
        .iter()
        .map(|(day, rs)| Ok((day.clone(), summarize(rs)?)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    let all = predictions.iter().collect::<Vec<_>>();
    let eligible = all
        .iter()
        .copied()
        .filter(|r| r.eligible)
        .collect::<Vec<_>>();
    // Few dates: show each cluster instead of reporting a misleading tight CI.
    let differences=days.iter().map(|(d,rs)|json!({"date":d,"samples":rs.len(),
        "mean_paired_log_loss_delta":rs.iter().map(|r|binary_log_loss(r.enhanced,f64::from(r.actual_up),1e-9)-binary_log_loss(r.base,f64::from(r.actual_up),1e-9)).sum::<f64>()/rs.len() as f64})).collect::<Vec<_>>();
    let report = json!({"protocol":contract.protocols().0,"actionable":false,"release_ready":false,"future_oos":false,
        "expert_context_indices":contract.context_indices(),"expert_context_names":contract.context_indices().iter().map(|&i|context_names()[i].clone()).collect::<Vec<_>>(),
        "stage_eligible_counts":stage_counts,"stage_columns":["expert_fit","gate_fit","holdout"],
        "gate_start_ms":gate_start,"test_start_ms":test_start,"all_holdout":summarize(&all)?,"eligible_holdout":summarize(&eligible)?,
        "daily_utc":daily,"paired_daily_differences":differences,"holdout_dates":days.len(),
        "flat_rows_excluded_from_binary_metrics":rows.iter().filter(|r|r.outcome==2).count(),
        "uncertainty":"Too few UTC dates for reliable regime-generalization intervals; report paired date clusters, not independent-checkpoint significance",
        "calibration":"none; no extra held-out calibration fit","selection":"predeclared single candidate; holdout labels scoring only",
        "limitations":["receipt/metadata reconstruction is not actual historical online availability","partial outer depth is an observed sum, not the full exchange book","no same-wall lifecycle attribution","historical research cohort previously explored; not pristine Future OOS"]});
    Ok(Evaluation {
        model,
        report,
        predictions,
    })
}
