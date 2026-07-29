use trading_system::{
    alpha::poly_markov::{
        DistanceState, FrozenPolyMarkovModelV1, FrozenTransitionTable, MarkovLeg,
        PolyMarkovObservation, project_poly_path,
    },
    features::poly_two_leg_time::SamplePhase,
    research::poly_markov::{PolyMarkovTrainingEvent, train_poly_markov_model},
};

fn row(
    leg: MarkovLeg,
    sample_phase: SamplePhase,
    from_state: DistanceState,
    probability_bucket: usize,
    mass: [f64; 5],
    events: usize,
) -> FrozenTransitionTable {
    FrozenTransitionTable {
        leg,
        sample_phase,
        volatility_bucket: 2,
        from_state,
        probability_bucket,
        terminal_state_mass: mass,
        independent_events: events,
        effective_samples: events as f64,
    }
}

fn model() -> FrozenPolyMarkovModelV1 {
    FrozenPolyMarkovModelV1 {
        schema_version: "poly-markov-model.v2".into(),
        model_version: "test-model".into(),
        protocol_hash: "two-leg-v1".into(),
        trained_through_ms: 900,
        z_boundaries: [-1.5, -0.5, 0.5, 1.5],
        probability_boundaries: vec![0.35, 0.50, 0.65],
        volatility_boundaries_bps: vec![10.0, 20.0, 35.0, 60.0],
        dirichlet_strength: 1.0,
        second_leg_prior_up_probability: 0.55,
        transition_tables: vec![
            row(
                MarkovLeg::First,
                SamplePhase::M0,
                DistanceState::NearStrike,
                2,
                [0.02, 0.08, 0.20, 0.40, 0.30],
                80,
            ),
            row(
                MarkovLeg::First,
                SamplePhase::M3,
                DistanceState::NearStrike,
                2,
                [0.02, 0.08, 0.20, 0.40, 0.30],
                80,
            ),
            row(
                MarkovLeg::Second,
                SamplePhase::M5,
                DistanceState::FarBelow,
                2,
                [0.65, 0.20, 0.10, 0.04, 0.01],
                50,
            ),
            row(
                MarkovLeg::Second,
                SamplePhase::M5,
                DistanceState::Below,
                2,
                [0.20, 0.30, 0.25, 0.20, 0.05],
                50,
            ),
            row(
                MarkovLeg::Second,
                SamplePhase::M5,
                DistanceState::NearStrike,
                2,
                [0.05, 0.15, 0.25, 0.35, 0.20],
                50,
            ),
            row(
                MarkovLeg::Second,
                SamplePhase::M8,
                DistanceState::NearStrike,
                0,
                [0.45, 0.30, 0.15, 0.08, 0.02],
                50,
            ),
            row(
                MarkovLeg::Second,
                SamplePhase::M5,
                DistanceState::Above,
                2,
                [0.02, 0.08, 0.20, 0.35, 0.35],
                50,
            ),
            row(
                MarkovLeg::Second,
                SamplePhase::M5,
                DistanceState::FarAbove,
                2,
                [0.01, 0.04, 0.10, 0.20, 0.65],
                50,
            ),
            row(
                MarkovLeg::Second,
                SamplePhase::M5,
                DistanceState::NearStrike,
                0,
                [0.45, 0.30, 0.15, 0.08, 0.02],
                50,
            ),
        ],
        shadow_actionable: false,
    }
}

#[test]
fn frozen_z_boundaries_assign_all_five_states_deterministically() {
    let model = model();
    assert_eq!(model.distance_state(-2.0), DistanceState::FarBelow);
    assert_eq!(model.distance_state(-1.5), DistanceState::Below);
    assert_eq!(model.distance_state(0.0), DistanceState::NearStrike);
    assert_eq!(model.distance_state(0.5), DistanceState::Above);
    assert_eq!(model.distance_state(2.0), DistanceState::FarAbove);
}

#[test]
fn every_frozen_transition_row_must_sum_to_one() {
    let mut model = model();
    assert!(model.validate().is_ok());
    model.transition_tables[0].terminal_state_mass[0] += 0.2;
    assert!(model.validate().is_err());
}

#[test]
fn m0_projection_marginalizes_the_second_leg_and_is_not_direct_multiplication() {
    let model = model();
    let projected = project_poly_path(
        &model,
        &PolyMarkovObservation {
            observation_id: "event-a:M0".into(),
            sample_time_ms: 1_000,
            phase: SamplePhase::M0,
            z_to_strike: 0.0,
            remaining_volatility_bps: 25.0,
            leg_up_probability: 0.60,
        },
        "two-leg-v1",
    );

    assert!(projected.ready);
    let probability = projected.up_probability.expect("projection");
    assert!((projected.terminal_state_mass.iter().sum::<f64>() - 1.0).abs() < 1e-9);
    assert!((probability - 0.60 * model.second_leg_prior_up_probability).abs() > 0.02);
}

#[test]
fn m5_projection_uses_observed_intermediate_state_and_second_leg_quote() {
    let model = model();
    let low = project_poly_path(
        &model,
        &PolyMarkovObservation {
            observation_id: "event-a:M5-low".into(),
            sample_time_ms: 1_000,
            phase: SamplePhase::M5,
            z_to_strike: 0.0,
            remaining_volatility_bps: 25.0,
            leg_up_probability: 0.20,
        },
        "two-leg-v1",
    );
    let high = project_poly_path(
        &model,
        &PolyMarkovObservation {
            observation_id: "event-a:M5-high".into(),
            sample_time_ms: 1_000,
            phase: SamplePhase::M5,
            z_to_strike: 0.0,
            remaining_volatility_bps: 25.0,
            leg_up_probability: 0.60,
        },
        "two-leg-v1",
    );

    assert!(low.ready && high.ready);
    assert!(high.up_probability.unwrap() > low.up_probability.unwrap());
}

#[test]
fn persisted_first_leg_projection_is_not_rewritten_by_a_later_quote() {
    let model = model();
    let early = project_poly_path(
        &model,
        &PolyMarkovObservation {
            observation_id: "event-a:M3".into(),
            sample_time_ms: 1_000,
            phase: SamplePhase::M3,
            z_to_strike: 0.0,
            remaining_volatility_bps: 25.0,
            leg_up_probability: 0.60,
        },
        "two-leg-v1",
    );
    let _later = project_poly_path(
        &model,
        &PolyMarkovObservation {
            observation_id: "event-a:M8".into(),
            sample_time_ms: 1_100,
            phase: SamplePhase::M8,
            z_to_strike: 0.0,
            remaining_volatility_bps: 25.0,
            leg_up_probability: 0.20,
        },
        "two-leg-v1",
    );
    let repeated = project_poly_path(
        &model,
        &PolyMarkovObservation {
            observation_id: "event-a:M3".into(),
            sample_time_ms: 1_000,
            phase: SamplePhase::M3,
            z_to_strike: 0.0,
            remaining_volatility_bps: 25.0,
            leg_up_probability: 0.60,
        },
        "two-leg-v1",
    );

    assert_eq!(early, repeated);
}

#[test]
fn unseen_cells_use_documented_smoothed_backoff() {
    let projected = project_poly_path(
        &model(),
        &PolyMarkovObservation {
            observation_id: "event-b:M5".into(),
            sample_time_ms: 1_000,
            phase: SamplePhase::M5,
            z_to_strike: -2.0,
            remaining_volatility_bps: 25.0,
            leg_up_probability: 0.95,
        },
        "two-leg-v1",
    );

    assert!(projected.ready);
    assert_ne!(projected.backoff_level, "exact");
    assert!(projected.effective_samples > 0.0);
}

#[test]
fn inference_rejects_future_trained_or_protocol_mismatched_models() {
    let observation = PolyMarkovObservation {
        observation_id: "event-c:M0".into(),
        sample_time_ms: 900,
        phase: SamplePhase::M0,
        z_to_strike: 0.0,
        remaining_volatility_bps: 25.0,
        leg_up_probability: 0.60,
    };
    let future = project_poly_path(&model(), &observation, "two-leg-v1");
    assert!(!future.ready);
    assert!(future.blockers.contains(&"model_not_prior".to_string()));

    let wrong_protocol = project_poly_path(
        &model(),
        &PolyMarkovObservation {
            sample_time_ms: 1_000,
            ..observation
        },
        "different-protocol",
    );
    assert!(!wrong_protocol.ready);
    assert!(
        wrong_protocol
            .blockers
            .contains(&"protocol_mismatch".to_string())
    );
}

#[test]
fn trainer_counts_each_timely_complete_event_once_per_phase() {
    let duplicated = PolyMarkovTrainingEvent {
        event_id: "event-1".into(),
        phase: SamplePhase::M5,
        sample_time_ms: 1_000,
        target_markout_ms: 1_600,
        timely: true,
        complete: true,
        from_z_to_strike: 0.0,
        to_z_to_strike: 1.0,
        remaining_volatility_bps: 25.0,
        leg_up_probability: 0.65,
    };
    let mut events = vec![duplicated.clone(), duplicated];
    events.push(PolyMarkovTrainingEvent {
        event_id: "bad".into(),
        timely: false,
        ..events[0].clone()
    });

    let trained = train_poly_markov_model(
        &events,
        "two-leg-v1",
        [-1.5, -0.5, 0.5, 1.5],
        vec![0.35, 0.50, 0.65],
        vec![10.0, 20.0, 35.0, 60.0],
        1.0,
    )
    .expect("train");

    assert_eq!(trained.transition_tables.len(), 1);
    assert_eq!(trained.transition_tables[0].independent_events, 1);
}

#[test]
fn model_version_binds_transition_contents_not_only_table_count() {
    let base = PolyMarkovTrainingEvent {
        event_id: "event-1".into(),
        phase: SamplePhase::M5,
        sample_time_ms: 1_000,
        target_markout_ms: 1_600,
        timely: true,
        complete: true,
        from_z_to_strike: 0.0,
        to_z_to_strike: 1.0,
        remaining_volatility_bps: 25.0,
        leg_up_probability: 0.65,
    };
    let first = train_poly_markov_model(
        std::slice::from_ref(&base),
        "two-leg-v1",
        [-1.5, -0.5, 0.5, 1.5],
        vec![0.35, 0.50, 0.65],
        vec![10.0, 20.0, 35.0, 60.0],
        1.0,
    )
    .unwrap();
    let changed = train_poly_markov_model(
        &[PolyMarkovTrainingEvent {
            to_z_to_strike: -1.0,
            ..base
        }],
        "two-leg-v1",
        [-1.5, -0.5, 0.5, 1.5],
        vec![0.35, 0.50, 0.65],
        vec![10.0, 20.0, 35.0, 60.0],
        1.0,
    )
    .unwrap();

    assert_ne!(first.model_version, changed.model_version);
}
