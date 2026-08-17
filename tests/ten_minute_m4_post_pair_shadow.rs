use std::fs;

use trading_system::research::{
    ten_minute_m2::{
        FrozenM2ProbabilityModel, M2Candidate, M2DatasetRow, M2Phase, freeze_m2_model,
    },
    ten_minute_m4::{
        M4FitConfig, M4PostPairDatasetRow, M4PostPairModelSpec, M4PostPairShadowAnchor,
        M4PostPairShadowLifecycle, M4PostPairShadowSnapshot, fit_m4_post_pair_model,
        initialize_m4_post_pair_shadow, initialize_m4_post_pair_shadow_event,
        load_m4_post_pair_shadow_state, update_m4_post_pair_shadow_at,
        update_m4_post_pair_shadow_event,
    },
};

#[test]
fn shadow_activates_only_after_both_phase_predictions() {
    let models = phase_models();
    let fusion = fusion_model(M4PostPairModelSpec::M2ZAndM3);
    let mut event = initialize_m4_post_pair_shadow_event(anchor()).unwrap();

    update_m4_post_pair_shadow_event(
        &mut event,
        1_120_500,
        &[snapshot("m2", 1_119_900, 100.2, Some(2.0))],
        &models,
        &fusion,
    )
    .unwrap();
    assert!(event.m2_z_up_probability.is_some());
    assert!(event.activation.is_none());

    update_m4_post_pair_shadow_event(
        &mut event,
        1_180_500,
        &[
            snapshot("m2", 1_119_900, 100.2, Some(2.0)),
            snapshot("m3", 1_179_900, 100.7, Some(5.0)),
        ],
        &models,
        &fusion,
    )
    .unwrap();
    let activation = event.activation.as_ref().expect("post-pair activation");
    assert_eq!(activation.strike_price, 100.7);
    assert_eq!(activation.activated_at_ms, 1_179_900);
    assert_eq!(activation.target_settlement_ms, 1_779_900);
    assert!(!activation.actionable);
}

#[test]
fn missing_momentum_fails_closed_when_selected_spec_requires_it() {
    let models = phase_models();
    let fusion = fusion_model(M4PostPairModelSpec::M2MomentumAndM3);
    let mut event = initialize_m4_post_pair_shadow_event(anchor()).unwrap();
    let snapshots = [
        snapshot("m2", 1_119_900, 100.2, None),
        snapshot("m3", 1_179_900, 100.7, Some(5.0)),
    ];

    update_m4_post_pair_shadow_event(&mut event, 1_185_001, &snapshots, &models, &fusion).unwrap();

    assert_eq!(event.lifecycle, M4PostPairShadowLifecycle::NotEvaluable);
    assert_eq!(event.reason.as_deref(), Some("missing_momentum"));
    assert!(event.activation.is_none());
}

#[test]
fn late_settlement_is_not_evaluable() {
    let models = phase_models();
    let fusion = fusion_model(M4PostPairModelSpec::M2ZAndM3);
    let mut event = initialize_m4_post_pair_shadow_event(anchor()).unwrap();
    let snapshots = [
        snapshot("m2", 1_119_900, 100.2, Some(2.0)),
        snapshot("m3", 1_179_900, 100.7, Some(5.0)),
    ];
    update_m4_post_pair_shadow_event(&mut event, 1_180_500, &snapshots, &models, &fusion).unwrap();
    update_m4_post_pair_shadow_event(&mut event, 1_785_001, &snapshots, &models, &fusion).unwrap();

    assert_eq!(event.lifecycle, M4PostPairShadowLifecycle::NotEvaluable);
    assert_eq!(event.reason.as_deref(), Some("late_settlement"));
    assert!(event.settlement.is_none());
}

#[test]
fn settlement_uses_first_agg_trade_in_timely_window() {
    let models = phase_models();
    let fusion = fusion_model(M4PostPairModelSpec::M2ZAndM3);
    let mut event = initialize_m4_post_pair_shadow_event(anchor()).unwrap();
    let mut snapshots = vec![
        snapshot("m2", 1_119_900, 100.2, Some(2.0)),
        snapshot("m3", 1_179_900, 100.7, Some(5.0)),
    ];
    update_m4_post_pair_shadow_event(&mut event, 1_180_500, &snapshots, &models, &fusion).unwrap();
    let mut wrong_source = snapshot("book", 1_780_000, 101.0, None);
    wrong_source.price_source = "BookTickerMid".to_string();
    snapshots.extend([
        wrong_source,
        snapshot("settle", 1_780_200, 101.2, None),
        snapshot("later", 1_780_300, 99.0, None),
    ]);
    update_m4_post_pair_shadow_event(&mut event, 1_781_000, &snapshots, &models, &fusion).unwrap();

    let settlement = event.settlement.as_ref().expect("settled event");
    assert_eq!(settlement.observation_id, "settle");
    assert_eq!(settlement.settlement_price, 101.2);
    assert_eq!(event.lifecycle, M4PostPairShadowLifecycle::Settled);
}

#[test]
fn persisted_shadow_recovers_and_appends_terminal_event_once() {
    let root = std::env::temp_dir().join(format!(
        "m4-post-pair-shadow-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let phase_dir = root.join("phase-source");
    let output_dir = root.join("shadow");
    fs::create_dir_all(&phase_dir).unwrap();
    for model in phase_models() {
        fs::write(
            phase_dir.join(format!("{}.json", model.candidate.name())),
            serde_json::to_vec_pretty(&model).unwrap(),
        )
        .unwrap();
    }
    let fusion_path = root.join("fusion.json");
    fs::write(
        &fusion_path,
        serde_json::to_vec_pretty(&fusion_model(M4PostPairModelSpec::M2ZAndM3)).unwrap(),
    )
    .unwrap();
    let pricing_path = root.join("pricing.csv");
    fs::write(
        &pricing_path,
        "schema_version,event_cluster_id,sample_time,window_start_time,strike_price,remaining_volatility_bps\n\
ten_minute_pricing_sample.v4,future-event,1970-01-01T00:16:40.500Z,1970-01-01T00:16:40.000Z,100.0,10.0\n",
    )
    .unwrap();
    let micro_path = root.join("micro.csv");
    fs::write(
        &micro_path,
        "schema_version,observation_id,sample_time,price,price_source,price_change_60s_bps,data_confidence,execution_grade\n\
microstructure.v3,m2,1970-01-01T00:18:39.900Z,100.2,AggTradeLast,2.0,High,true\n\
microstructure.v3,m3,1970-01-01T00:19:39.900Z,100.7,AggTradeLast,5.0,High,true\n\
microstructure.v3,settle,1970-01-01T00:29:40.200Z,101.2,AggTradeLast,,High,true\n",
    )
    .unwrap();

    initialize_m4_post_pair_shadow(
        &fusion_path,
        &phase_dir,
        &pricing_path,
        &micro_path,
        &output_dir,
        1_000_000,
    )
    .unwrap();
    let overwrite = initialize_m4_post_pair_shadow(
        &fusion_path,
        &phase_dir,
        &pricing_path,
        &micro_path,
        &output_dir,
        1_000_001,
    )
    .expect_err("refuse incompatible reinitialization");
    assert!(overwrite.to_string().contains("refusing to overwrite"));
    let first = update_m4_post_pair_shadow_at(&output_dir, 1_781_000).unwrap();
    assert_eq!(first.appended_rows, 1);
    assert_eq!(
        first.state.events[0].lifecycle,
        M4PostPairShadowLifecycle::Settled
    );
    let second = update_m4_post_pair_shadow_at(&output_dir, 1_781_500).unwrap();
    assert_eq!(second.appended_rows, 0);
    assert_eq!(
        second.state,
        load_m4_post_pair_shadow_state(&output_dir).unwrap()
    );

    fs::remove_dir_all(root).unwrap();
}

fn anchor() -> M4PostPairShadowAnchor {
    M4PostPairShadowAnchor {
        event_cluster_id: "future-event".to_string(),
        anchor_sample_time_ms: 1_000_500,
        window_start_ms: 1_000_000,
        strike_price: 100.0,
        m0_remaining_volatility_bps: 10.0,
    }
}

fn snapshot(id: &str, time: i64, price: f64, momentum: Option<f64>) -> M4PostPairShadowSnapshot {
    M4PostPairShadowSnapshot {
        observation_id: id.to_string(),
        sample_time_ms: time,
        price,
        price_change_60s_bps: momentum,
        price_source: "AggTradeLast".to_string(),
        high_confidence: true,
        execution_grade: true,
    }
}

fn phase_models() -> Vec<FrozenM2ProbabilityModel> {
    [
        (M2Candidate::M2ZOnly, vec![0.0, 1.0]),
        (M2Candidate::M2ZMomentum, vec![0.0, 1.0, 0.0]),
        (M2Candidate::M3DistanceShadow, vec![0.0, 1.0]),
    ]
    .into_iter()
    .map(|(candidate, coefficients)| {
        let phase = candidate.phase();
        freeze_m2_model(
            candidate,
            "post-pair-shadow-test",
            500_000,
            &[
                phase_training_row("a", 100_000, 480_000, phase, -1.0),
                phase_training_row("b", 200_000, 500_000, phase, 1.0),
            ],
            coefficients,
            0.03,
        )
        .unwrap()
    })
    .collect()
}

fn phase_training_row(
    id: &str,
    observation_time_ms: i64,
    target_settlement_ms: i64,
    phase: M2Phase,
    value: f64,
) -> M2DatasetRow {
    M2DatasetRow {
        event_cluster_id: id.to_string(),
        phase,
        window_start_ms: observation_time_ms - phase.elapsed_ms(),
        observation_time_ms,
        observation_id: id.to_string(),
        target_settlement_ms,
        strike_price: 100.0,
        current_price: 100.0 + value / 10.0,
        distance_to_strike_bps: value * 10.0,
        m0_remaining_volatility_bps: 10.0,
        remaining_secs: phase.remaining_secs(),
        z_remaining: value,
        price_change_60s_bps: Some(value),
        actual_up: value > 0.0,
    }
}

fn fusion_model(
    spec: M4PostPairModelSpec,
) -> trading_system::research::ten_minute_m4::M4PostPairProbabilityModel {
    let rows = [
        (100_000, 0.2, 0.25, 0.3, false),
        (200_000, 0.35, 0.4, 0.45, false),
        (300_000, 0.65, 0.6, 0.55, true),
        (400_000, 0.8, 0.75, 0.7, true),
    ]
    .into_iter()
    .enumerate()
    .map(
        |(index, (activated, z, momentum, m3, actual_up))| M4PostPairDatasetRow {
            event_cluster_id: format!("train-{index}"),
            activated_at_ms: activated,
            target_settlement_ms: activated + 600_000,
            strike_price: 100.0,
            settlement_price: if actual_up { 101.0 } else { 99.0 },
            activation_price_source_id: format!("a-{index}"),
            settlement_price_source_id: format!("s-{index}"),
            m2_observation_time_ms: activated - 60_000,
            m3_observation_time_ms: activated,
            m2_z_model_version: "z".to_string(),
            m2_momentum_model_version: "momentum".to_string(),
            m3_model_version: "m3".to_string(),
            m2_z_up_probability: z,
            m2_momentum_up_probability: momentum,
            m3_up_probability: m3,
            actual_up,
            session: "asia".to_string(),
            volatility_regime: "low".to_string(),
            actionable: false,
        },
    )
    .collect::<Vec<_>>();
    fit_m4_post_pair_model("sha256:test", &rows, spec, &M4FitConfig::default()).unwrap()
}
