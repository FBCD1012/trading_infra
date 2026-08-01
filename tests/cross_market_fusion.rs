use trading_system::{
    alpha::cross_market_fusion::{
        FrozenCrossMarketFusionModelV1, FrozenFusionValidation, FrozenLikelihoodTable,
        FusionFilterStateV1, FusionObservationV1, update_fused_probability,
    },
    features::poly_two_leg_time::SamplePhase,
    research::cross_market_fusion::{
        CrossMarketFusionTrainingEvent, train_cross_market_fusion_model,
    },
};

fn likelihood(
    phase: SamplePhase,
    binance_bucket: usize,
    poly_bucket: usize,
    up: f64,
    down: f64,
) -> FrozenLikelihoodTable {
    FrozenLikelihoodTable {
        phase,
        binance_probability_bucket: binance_bucket,
        poly_probability_bucket: poly_bucket,
        up_likelihood: up,
        down_likelihood: down,
        independent_events: 100,
        effective_samples: 100.0,
    }
}

fn model() -> FrozenCrossMarketFusionModelV1 {
    let mut conditional_likelihood_tables = Vec::new();
    for phase in [
        SamplePhase::M0,
        SamplePhase::M3,
        SamplePhase::M5,
        SamplePhase::M8,
    ] {
        conditional_likelihood_tables.extend([
            likelihood(phase, 1, 0, 0.20, 0.60),
            likelihood(phase, 1, 1, 0.20, 0.20),
            likelihood(phase, 1, 2, 0.60, 0.20),
        ]);
    }
    FrozenCrossMarketFusionModelV1 {
        schema_version: "cross-market-fusion-model.v1".into(),
        model_version: "fusion-test".into(),
        protocol_hash: "fusion-protocol-v1".into(),
        trained_through_ms: 900,
        probability_boundaries: vec![0.40, 0.60],
        conditional_likelihood_tables,
        dirichlet_strength: 1.0,
        validation: FrozenFusionValidation {
            independent_events: 500,
            brier_score: Some(0.18),
            log_loss: Some(0.55),
            drift_blocked: false,
            blockers: Vec::new(),
        },
        shadow_actionable: false,
    }
}

fn observation(id: &str, phase: SamplePhase, sample_time_ms: i64) -> FusionObservationV1 {
    FusionObservationV1 {
        observation_id: id.into(),
        sample_time_ms,
        poly_observed_ms: sample_time_ms - 10,
        binance_observed_ms: sample_time_ms - 5,
        phase,
        poly_up_probability: Some(0.75),
        binance_up_probability: Some(0.55),
    }
}

#[test]
fn posterior_is_bounded_and_conditioned_evidence_does_not_naively_double_log_odds() {
    let mut state = FusionFilterStateV1::default();
    let fused = update_fused_probability(
        &model(),
        &observation("event-1:M0", SamplePhase::M0, 1_000),
        "fusion-protocol-v1",
        &mut state,
    );

    let posterior = fused.fused_up_probability.expect("posterior");
    assert!((0.0..=1.0).contains(&posterior));
    let naive = logistic(logit(0.55) + logit(0.75));
    assert!(posterior > 0.55);
    assert!(posterior < naive);
}

#[test]
fn four_phase_forward_filter_is_deterministic() {
    let observations = [
        observation("event-2:M0", SamplePhase::M0, 1_000),
        observation("event-2:M3", SamplePhase::M3, 1_100),
        observation("event-2:M5", SamplePhase::M5, 1_200),
        observation("event-2:M8", SamplePhase::M8, 1_300),
    ];
    let mut left = FusionFilterStateV1::default();
    let mut right = FusionFilterStateV1::default();
    let left_values = observations
        .iter()
        .map(|item| update_fused_probability(&model(), item, "fusion-protocol-v1", &mut left))
        .collect::<Vec<_>>();
    let right_values = observations
        .iter()
        .map(|item| update_fused_probability(&model(), item, "fusion-protocol-v1", &mut right))
        .collect::<Vec<_>>();

    assert_eq!(left_values, right_values);
    assert_eq!(left, right);
}

#[test]
fn exact_likelihood_is_conditioned_on_binance_bucket_and_phase() {
    let mut conditioned = model();
    conditioned.conditional_likelihood_tables.extend([
        likelihood(SamplePhase::M0, 2, 0, 0.10, 0.45),
        likelihood(SamplePhase::M0, 2, 1, 0.15, 0.45),
        likelihood(SamplePhase::M0, 2, 2, 0.75, 0.10),
    ]);
    let mut low_binance = observation("low", SamplePhase::M0, 1_000);
    low_binance.binance_up_probability = Some(0.55);
    let mut high_binance = observation("high", SamplePhase::M0, 1_000);
    high_binance.binance_up_probability = Some(0.75);

    let low = update_fused_probability(
        &conditioned,
        &low_binance,
        "fusion-protocol-v1",
        &mut FusionFilterStateV1::default(),
    );
    let high = update_fused_probability(
        &conditioned,
        &high_binance,
        "fusion-protocol-v1",
        &mut FusionFilterStateV1::default(),
    );

    assert_eq!(low.backoff_level, "exact");
    assert_eq!(high.backoff_level, "exact");
    assert!(high.fused_up_probability.unwrap() > low.fused_up_probability.unwrap());
}

#[test]
fn sparse_exact_cell_uses_documented_backoff() {
    let mut item = observation("backoff", SamplePhase::M0, 1_000);
    item.binance_up_probability = Some(0.90);
    let fused = update_fused_probability(
        &model(),
        &item,
        "fusion-protocol-v1",
        &mut FusionFilterStateV1::default(),
    );

    assert!(fused.ready);
    assert_eq!(fused.backoff_level, "phase_poly");
}

#[test]
fn pure_prior_without_independent_samples_is_not_ready() {
    let mut empty = model();
    empty.conditional_likelihood_tables.clear();
    let fused = update_fused_probability(
        &empty,
        &observation("prior-only", SamplePhase::M0, 1_000),
        "fusion-protocol-v1",
        &mut FusionFilterStateV1::default(),
    );

    assert!(!fused.ready);
    assert!(fused.fused_up_probability.is_none());
    assert!(
        fused
            .blockers
            .contains(&"no_empirical_fusion_evidence".to_string())
    );
}

#[test]
fn model_version_changes_when_training_outcomes_change() {
    let events = (0..20)
        .map(|index| CrossMarketFusionTrainingEvent {
            event_id: format!("event-{index}"),
            observation_id: format!("event-{index}:M0"),
            phase: SamplePhase::M0,
            sample_time_ms: 1_000 + index,
            target_markout_ms: 2_000 + index,
            timely: true,
            complete: true,
            poly_up_probability: if index % 2 == 0 { 0.80 } else { 0.20 },
            binance_up_probability: 0.50,
            up_win: index % 2 == 0,
        })
        .collect::<Vec<_>>();
    let baseline =
        train_cross_market_fusion_model(&events, "fusion-protocol-v1", vec![0.40, 0.60], 1.0)
            .unwrap();
    let mut changed = events;
    changed[0].up_win = !changed[0].up_win;
    let changed =
        train_cross_market_fusion_model(&changed, "fusion-protocol-v1", vec![0.40, 0.60], 1.0)
            .unwrap();

    assert_ne!(baseline.model_version, changed.model_version);
}

#[test]
fn future_inputs_future_models_and_phase_regressions_are_rejected() {
    let mut future_quote = observation("future", SamplePhase::M0, 1_000);
    future_quote.poly_observed_ms = 1_001;
    let future = update_fused_probability(
        &model(),
        &future_quote,
        "fusion-protocol-v1",
        &mut FusionFilterStateV1::default(),
    );
    assert!(!future.ready);
    assert!(future.blockers.contains(&"future_observation".to_string()));

    let at_training_boundary = update_fused_probability(
        &model(),
        &observation("boundary", SamplePhase::M0, 900),
        "fusion-protocol-v1",
        &mut FusionFilterStateV1::default(),
    );
    assert!(!at_training_boundary.ready);
    assert!(
        at_training_boundary
            .blockers
            .contains(&"model_not_prior".to_string())
    );

    let mut state = FusionFilterStateV1::default();
    let _ = update_fused_probability(
        &model(),
        &observation("m5", SamplePhase::M5, 1_000),
        "fusion-protocol-v1",
        &mut state,
    );
    let regression = update_fused_probability(
        &model(),
        &observation("m3", SamplePhase::M3, 1_100),
        "fusion-protocol-v1",
        &mut state,
    );
    assert!(!regression.ready);
    assert!(
        regression
            .blockers
            .contains(&"phase_regression".to_string())
    );
}

#[test]
fn repeated_observation_id_is_idempotent() {
    let mut state = FusionFilterStateV1::default();
    let item = observation("same", SamplePhase::M0, 1_000);
    let first = update_fused_probability(&model(), &item, "fusion-protocol-v1", &mut state);
    let state_after_first = state.clone();
    let repeated = update_fused_probability(&model(), &item, "fusion-protocol-v1", &mut state);

    assert_eq!(first, repeated);
    assert_eq!(state, state_after_first);
}

#[test]
fn trainer_learns_a_predictive_poly_lead_conditioned_on_binance() {
    let events = (0..80)
        .map(|index| {
            let up_win = index % 2 == 0;
            CrossMarketFusionTrainingEvent {
                event_id: format!("event-{index}"),
                observation_id: format!("event-{index}:M0"),
                phase: SamplePhase::M0,
                sample_time_ms: 1_000 + index,
                target_markout_ms: 2_000 + index,
                timely: true,
                complete: true,
                poly_up_probability: if up_win { 0.80 } else { 0.20 },
                binance_up_probability: 0.50,
                up_win,
            }
        })
        .collect::<Vec<_>>();
    let trained =
        train_cross_market_fusion_model(&events, "fusion-protocol-v1", vec![0.40, 0.60], 1.0)
            .expect("train");
    let fused = update_fused_probability(
        &trained,
        &FusionObservationV1 {
            observation_id: "future:M0".into(),
            sample_time_ms: 3_000,
            poly_observed_ms: 2_990,
            binance_observed_ms: 2_995,
            phase: SamplePhase::M0,
            poly_up_probability: Some(0.80),
            binance_up_probability: Some(0.50),
        },
        "fusion-protocol-v1",
        &mut FusionFilterStateV1::default(),
    );

    assert!(fused.ready);
    assert!(fused.fused_up_probability.unwrap() > 0.70);
}

fn logit(probability: f64) -> f64 {
    (probability / (1.0 - probability)).ln()
}

fn logistic(value: f64) -> f64 {
    1.0 / (1.0 + (-value).exp())
}
