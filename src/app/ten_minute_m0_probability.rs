use std::{collections::HashSet, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::{
    alpha::{
        M0ModelKind, M0ProbabilityInput, TenMinutePricingContextV1,
        estimate_structural_probability, predict_m0_probability,
    },
    config::TenMinuteM0ProbabilityConfig,
    features::ten_minute_m0_probability::{
        PolyEligibility, build_m0_internal_input, build_m0_poly_input,
    },
    research::{
        ten_minute_m0_probability::load_m0_model,
        ten_minute_m0_validation::{
            M0MetricSummary, M0ProbabilityReadiness, load_m0_validation_state,
        },
    },
};
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_row};

pub const M0_RUNTIME_SCHEMA_VERSION: &str = "ten-minute-m0-runtime.v1";
const M0_PREDICTION_SCHEMA_VERSION: &str = "ten-minute-m0-prediction.v1";
const PREDICTION_HEADER: &str = "schema_version,event_cluster_id,sample_time_ms,target_settlement_ms,protocol_hash,raw_structural_up_probability,internal_model_version,internal_up_probability,poly_model_version,poly_up_probability,readiness,future_events,blockers,order_book_ready,poly_quote_age_ms";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct M0RuntimeChannelV1 {
    pub available: bool,
    pub model_version: Option<String>,
    pub up_probability: Option<f64>,
    pub down_probability: Option<f64>,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0RuntimeValidationV1 {
    pub readiness: M0ProbabilityReadiness,
    pub future_events: usize,
    pub required_future_events: usize,
    pub metrics: M0MetricSummary,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct M0RuntimeSnapshotV1 {
    pub schema_version: String,
    pub generated_at_ms: i64,
    pub event_cluster_id: String,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub protocol_hash: String,
    pub raw_structural_up_probability: Option<f64>,
    pub internal: M0RuntimeChannelV1,
    pub poly: M0RuntimeChannelV1,
    pub validation: M0RuntimeValidationV1,
    pub order_book_ready: bool,
    pub poly_quote_age_ms: Option<i64>,
    pub blockers: Vec<String>,
}

pub struct M0ProbabilityRuntime {
    enabled: bool,
    protocol_hash: String,
    internal_model_path: PathBuf,
    poly_model_path: PathBuf,
    validation_state_path: PathBuf,
    predictions_path: PathBuf,
    runtime_state_path: PathBuf,
    poly_quote_max_age_ms: i64,
    min_future_events: usize,
    emitted_events: HashSet<String>,
}

impl M0ProbabilityRuntime {
    pub fn new(config: &TenMinuteM0ProbabilityConfig) -> Self {
        Self {
            enabled: config.enabled,
            protocol_hash: config.protocol_hash(),
            internal_model_path: PathBuf::from(&config.internal_model_path),
            poly_model_path: PathBuf::from(&config.poly_model_path),
            validation_state_path: PathBuf::from(&config.validation_state_path),
            predictions_path: PathBuf::from(&config.predictions_path),
            runtime_state_path: PathBuf::from(&config.runtime_state_path),
            poly_quote_max_age_ms: config.poly_quote_max_age_ms,
            min_future_events: config.min_future_events,
            emitted_events: HashSet::new(),
        }
    }

    pub fn observe_context(
        &mut self,
        context: &TenMinutePricingContextV1,
    ) -> anyhow::Result<Option<M0RuntimeSnapshotV1>> {
        if !self.enabled || !is_m0_context(context) {
            return Ok(None);
        }
        let event_cluster_id = format!("tmp-event-v1-{}", context.base.window_start_ms);
        if self.emitted_events.contains(&event_cluster_id) {
            return Ok(None);
        }

        let raw_structural_up_probability =
            estimate_structural_probability(context).raw_structural_up_probability;
        let internal = self.internal_prediction(context);
        let poly = self.poly_prediction(context);
        let validation = self.validation_view(&internal, &poly);
        let mut blockers = validation.blockers.clone();
        blockers.extend(internal.blockers.iter().cloned());
        blockers.extend(poly.blockers.iter().cloned());
        blockers.sort();
        blockers.dedup();
        let snapshot = M0RuntimeSnapshotV1 {
            schema_version: M0_RUNTIME_SCHEMA_VERSION.to_string(),
            generated_at_ms: context.generated_at_ms,
            event_cluster_id,
            window_start_ms: context.base.window_start_ms,
            target_settlement_ms: context.base.target_settlement_ms,
            protocol_hash: self.protocol_hash.clone(),
            raw_structural_up_probability,
            internal,
            poly,
            validation,
            order_book_ready: context.order_book.ready && context.order_book.execution_grade,
            poly_quote_age_ms: context.cross_market.quote_age_ms,
            blockers,
        };

        append_prediction(&self.predictions_path, &snapshot)?;
        trading_infra::storage::atomic_json::write_pretty_durable(
            &self.runtime_state_path,
            &snapshot,
        )?;
        self.emitted_events
            .insert(snapshot.event_cluster_id.clone());
        Ok(Some(snapshot))
    }

    fn internal_prediction(&self, context: &TenMinutePricingContextV1) -> M0RuntimeChannelV1 {
        let input = match build_m0_internal_input(context) {
            Ok(input) => input,
            Err(error) => return unavailable_channel(error.to_string()),
        };
        let model = match load_m0_model(
            &self.internal_model_path,
            M0ModelKind::Internal,
            &self.protocol_hash,
        ) {
            Ok(model) => model,
            Err(error) => return unavailable_channel(error.to_string()),
        };
        match predict_m0_probability(
            &model,
            M0ProbabilityInput::Internal(&input),
            context.generated_at_ms,
        ) {
            Ok(prediction) => M0RuntimeChannelV1 {
                available: true,
                model_version: Some(model.model_version),
                up_probability: Some(prediction.up_probability),
                down_probability: Some(prediction.down_probability),
                blockers: Vec::new(),
            },
            Err(error) => unavailable_channel(error.to_string()),
        }
    }

    fn poly_prediction(&self, context: &TenMinutePricingContextV1) -> M0RuntimeChannelV1 {
        let input = match build_m0_poly_input(context, self.poly_quote_max_age_ms) {
            Ok(PolyEligibility::Available(input)) => input,
            Ok(PolyEligibility::Unavailable { blockers }) => {
                return M0RuntimeChannelV1 {
                    blockers,
                    ..Default::default()
                };
            }
            Err(error) => return unavailable_channel(error.to_string()),
        };
        let model = match load_m0_model(
            &self.poly_model_path,
            M0ModelKind::PolyChallenger,
            &self.protocol_hash,
        ) {
            Ok(model) => model,
            Err(error) => return unavailable_channel(error.to_string()),
        };
        match predict_m0_probability(
            &model,
            M0ProbabilityInput::Poly(&input),
            context.generated_at_ms,
        ) {
            Ok(prediction) => M0RuntimeChannelV1 {
                available: true,
                model_version: Some(model.model_version),
                up_probability: Some(prediction.up_probability),
                down_probability: Some(prediction.down_probability),
                blockers: Vec::new(),
            },
            Err(error) => unavailable_channel(error.to_string()),
        }
    }

    fn validation_view(
        &self,
        internal: &M0RuntimeChannelV1,
        poly: &M0RuntimeChannelV1,
    ) -> M0RuntimeValidationV1 {
        let state = match load_m0_validation_state(&self.validation_state_path, &self.protocol_hash)
        {
            Ok(state) => state,
            Err(error) => {
                return M0RuntimeValidationV1 {
                    readiness: M0ProbabilityReadiness::ResearchProbability,
                    future_events: 0,
                    required_future_events: self.min_future_events,
                    metrics: M0MetricSummary::default(),
                    blockers: vec![error.to_string()],
                };
            }
        };
        let mut blockers = state.future_report.blockers.clone();
        if internal.model_version.as_deref() != Some(&state.internal_model_version) {
            blockers.push("internal_model_validation_identity_mismatch".to_string());
        }
        if poly.available && poly.model_version.as_deref() != state.poly_model_version.as_deref() {
            blockers.push("poly_model_validation_identity_mismatch".to_string());
        }
        blockers.sort();
        blockers.dedup();
        M0RuntimeValidationV1 {
            readiness: if blockers.is_empty() {
                state.future_report.readiness
            } else {
                M0ProbabilityReadiness::ResearchProbability
            },
            future_events: state.future_report.internal.events,
            required_future_events: self.min_future_events,
            metrics: state.future_report.internal,
            blockers,
        }
    }
}

fn is_m0_context(context: &TenMinutePricingContextV1) -> bool {
    let elapsed_ms = context
        .generated_at_ms
        .saturating_sub(context.base.window_start_ms);
    context.schema_version == "ten_minute_pricing_context.v1"
        && context.base.window_start_ms >= 0
        && context
            .base
            .target_settlement_ms
            .saturating_sub(context.base.window_start_ms)
            == 600_000
        && (0..60_000).contains(&elapsed_ms)
}

fn unavailable_channel(blocker: String) -> M0RuntimeChannelV1 {
    M0RuntimeChannelV1 {
        blockers: vec![blocker],
        ..Default::default()
    }
}

fn append_prediction(path: &std::path::Path, snapshot: &M0RuntimeSnapshotV1) -> anyhow::Result<()> {
    append_csv_row(
        path,
        PREDICTION_HEADER,
        &[
            M0_PREDICTION_SCHEMA_VERSION.to_string(),
            snapshot.event_cluster_id.clone(),
            snapshot.generated_at_ms.to_string(),
            snapshot.target_settlement_ms.to_string(),
            snapshot.protocol_hash.clone(),
            optional_f64(snapshot.raw_structural_up_probability),
            snapshot.internal.model_version.clone().unwrap_or_default(),
            optional_f64(snapshot.internal.up_probability),
            snapshot.poly.model_version.clone().unwrap_or_default(),
            optional_f64(snapshot.poly.up_probability),
            format!("{:?}", snapshot.validation.readiness),
            snapshot.validation.future_events.to_string(),
            snapshot.blockers.join(";"),
            snapshot.order_book_ready.to_string(),
            snapshot
                .poly_quote_age_ms
                .map(|value| value.to_string())
                .unwrap_or_default(),
        ],
        CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
    )
}

fn optional_f64(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:.12}"))
        .unwrap_or_default()
}
