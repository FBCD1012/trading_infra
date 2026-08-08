use trading_system::research::{
    cross_market_fusion_training::{
        cross_market_model_suite_readiness, persist_cross_market_model_suite,
        train_cross_market_model_suite,
    },
    poly_two_leg_report::PolyTwoLegReportRow,
};
use trading_system::{
    alpha::poly_markov::{DistanceState, MarkovLeg},
    features::poly_two_leg_time::SamplePhase,
};

fn rows() -> Vec<PolyTwoLegReportRow> {
    (0..12)
        .flat_map(|event_index| {
            let event_start_ms = event_index * 600_000;
            let up_win = event_index % 2 == 0;
            [("M0", 0), ("M3", 180_000), ("M5", 300_000), ("M8", 480_000)]
                .into_iter()
                .map(move |(phase, offset)| {
                    let mut row = PolyTwoLegReportRow::from_complete_event(
                        &format!("event-{event_index}"),
                        phase,
                        event_start_ms + offset,
                        up_win,
                        if up_win { 0.65 } else { 0.35 },
                        if up_win { 0.60 } else { 0.40 },
                        if up_win { 0.70 } else { 0.30 },
                    );
                    row.target_markout_ms = event_start_ms + 600_000;
                    row.z_to_strike = Some(if up_win { 0.4 } else { -0.4 });
                    row.remaining_volatility_bps = Some(25.0);
                    row.active_leg_up_probability = Some(if up_win { 0.65 } else { 0.35 });
                    row
                })
        })
        .collect()
}

#[test]
fn suite_trains_markov_then_fusion_on_strictly_later_events() {
    let suite = train_cross_market_model_suite(&rows(), 0.70).expect("train suite");

    assert_eq!(suite.markov_training_events, 8);
    assert_eq!(suite.fusion_training_events, 3);
    assert!(suite.markov.trained_through_ms < suite.fusion.trained_through_ms);
    assert!(!suite.markov.shadow_actionable);
    assert!(!suite.fusion.shadow_actionable);
    assert!(
        suite
            .fusion
            .validation
            .blockers
            .contains(&"future_validation_required".to_string())
    );
}

#[test]
fn suite_rejects_rows_without_raw_replay_features() {
    let mut input = rows();
    for row in &mut input {
        row.z_to_strike = None;
    }

    let error =
        train_cross_market_model_suite(&input, 0.70).expect_err("raw z-to-strike is required");

    assert!(
        error
            .to_string()
            .contains("missing complete raw phase, probability, volatility, or z_to_strike")
    );
}

#[test]
fn suite_ignores_settled_events_that_lack_complete_raw_replay_features() {
    let mut input = rows();
    let mut incomplete = rows();
    for row in &mut incomplete {
        row.event_cluster_id = format!("incomplete-{}", row.event_cluster_id);
        row.sample_time_ms -= 20_000_000;
        row.target_markout_ms -= 20_000_000;
        row.z_to_strike = None;
    }
    incomplete.extend(input);
    input = incomplete;

    let suite = train_cross_market_model_suite(&input, 0.70)
        .expect("incomplete legacy events must not poison eligible training events");

    assert_eq!(suite.markov_training_events, 8);
    assert_eq!(suite.fusion_training_events, 3);
}

#[test]
fn readiness_reports_missing_binance_fair_events_without_training() {
    let mut input = rows();
    for row in &mut input {
        row.binance_ready = false;
        row.binance_fair_up_probability = None;
        row.binance_model_version.clear();
    }

    let readiness = cross_market_model_suite_readiness(&input, 0.70)
        .expect("readiness inspection must not require model training");

    assert!(readiness.raw_complete_events >= 4);
    assert_eq!(readiness.fusion_complete_events, 0);
    assert!(
        readiness
            .blockers
            .contains(&"binance_fair_training_events_missing".to_string())
    );
}

#[test]
fn suite_models_are_persisted_atomically() {
    let suite = train_cross_market_model_suite(&rows(), 0.70).unwrap();
    let root =
        std::env::temp_dir().join(format!("cross-market-model-suite-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let markov_path = root.join("models/markov.json");
    let fusion_path = root.join("models/fusion.json");

    persist_cross_market_model_suite(&suite, &markov_path, &fusion_path).unwrap();

    assert!(markov_path.exists());
    assert!(fusion_path.exists());
    let markov: serde_json::Value =
        serde_json::from_slice(&std::fs::read(markov_path).unwrap()).unwrap();
    let fusion: serde_json::Value =
        serde_json::from_slice(&std::fs::read(fusion_path).unwrap()).unwrap();
    assert_eq!(markov["shadow_actionable"], false);
    assert_eq!(fusion["shadow_actionable"], false);
}

#[test]
fn first_leg_training_targets_the_observed_m5_state_not_the_m10_outcome() {
    let mut input = rows();
    for row in &mut input {
        if matches!(row.sample_phase.as_str(), "M0" | "M3") {
            row.z_to_strike = Some(0.0);
        } else {
            row.z_to_strike = Some(0.70);
        }
    }
    let suite = train_cross_market_model_suite(&input, 0.70).unwrap();
    let table = suite
        .markov
        .transition_tables
        .iter()
        .find(|table| {
            table.leg == MarkovLeg::First
                && table.sample_phase == SamplePhase::M0
                && table.from_state == DistanceState::NearStrike
                && table.probability_bucket == 3
        })
        .expect("M0 high-probability first-leg table");

    assert!(
        table.terminal_state_mass[DistanceState::Above.index()]
            > table.terminal_state_mass[DistanceState::FarBelow.index()]
    );
}
