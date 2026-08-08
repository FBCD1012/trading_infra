use std::collections::{BTreeMap, BTreeSet};

use trading_system::{
    config::CrossMarketFusionGovernanceConfig,
    features::poly_two_leg_time::SamplePhase,
    research::cross_market_fusion_state::{
        CrossMarketFusionState, FusionDataset, FusionGovernanceObservation, FusionGovernanceStage,
        FusionValidationEvidence, FusionVersionBinding, FusionWindowUpdate,
        acquire_fusion_state_lock, apply_fusion_window, fusion_state_hash, load_fusion_state,
        persist_fusion_state_atomic, wait_for_fusion_training_inputs,
    },
};

fn config() -> CrossMarketFusionGovernanceConfig {
    CrossMarketFusionGovernanceConfig {
        enabled: true,
        state_path: "unused.json".into(),
        min_calibration_events: 4,
        min_calibration_hours: 18,
        min_events_per_utc_session: 1,
        min_future_events: 4,
        min_future_windows: 2,
        max_ece: 0.04,
        min_positive_edge_window_ratio: 0.75,
        require_positive_ev_ci_lower: true,
        require_positive_edge_ci_lower: true,
        auto_register_paper: false,
        auto_register_live: false,
    }
}

fn versions() -> FusionVersionBinding {
    FusionVersionBinding {
        markov_model_version: "markov-v1".into(),
        binance_model_version: "binance-v4".into(),
        fusion_model_version: "fusion-v1".into(),
        feature_version: "poly-two-leg-context-v3-anchor".into(),
        time_protocol_version: "poly-two-leg-time-v1".into(),
        payout_version: "event-contract-0.8--1.v1".into(),
        sample_schema_version: "poly_two_leg_sample.v2".into(),
        markout_schema_version: "poly_two_leg_markout.v2".into(),
    }
}

fn observations(event_times: &[(&str, i64)]) -> Vec<FusionGovernanceObservation> {
    event_times
        .iter()
        .flat_map(|(event_id, event_time_ms)| {
            [
                SamplePhase::M0,
                SamplePhase::M3,
                SamplePhase::M5,
                SamplePhase::M8,
            ]
            .into_iter()
            .map(move |phase| FusionGovernanceObservation {
                event_id: (*event_id).to_string(),
                sample_time_ms: *event_time_ms + phase_offset_ms(phase),
                phase,
            })
        })
        .collect()
}

fn phase_offset_ms(phase: SamplePhase) -> i64 {
    match phase {
        SamplePhase::M0 => 0,
        SamplePhase::M3 => 180_000,
        SamplePhase::M5 => 300_000,
        SamplePhase::M8 => 480_000,
    }
}

fn update(
    id: &str,
    dataset: FusionDataset,
    event_times: &[(&str, i64)],
    evidence: Option<FusionValidationEvidence>,
) -> FusionWindowUpdate {
    let first_event_ms = event_times.first().map_or(0, |(_, time)| *time);
    let window_start_ms = first_event_ms.div_euclid(7_200_000) * 7_200_000;
    FusionWindowUpdate {
        window_id: id.into(),
        window_start_ms,
        window_end_ms: window_start_ms + 7_200_000,
        finalized_at_ms: window_start_ms + 7_800_000,
        dataset,
        expected_event_ids: event_times
            .iter()
            .map(|(event_id, _)| (*event_id).to_string())
            .collect(),
        observations: observations(event_times),
        evidence,
        versions: versions(),
    }
}

fn complete_calibration(state: &mut CrossMarketFusionState) {
    for (index, (event_id, event_time_ms)) in [
        ("e0", 3_600_000),
        ("e1", 7 * 3_600_000),
        ("e2", 13 * 3_600_000),
        ("e3", 19 * 3_600_000),
    ]
    .into_iter()
    .enumerate()
    {
        apply_fusion_window(
            state,
            &config(),
            &update(
                &format!("calibration-{index}"),
                FusionDataset::Calibration,
                &[(event_id, event_time_ms)],
                None,
            ),
        )
        .expect("apply calibration window");
    }
}

fn passing_evidence() -> FusionValidationEvidence {
    FusionValidationEvidence {
        eligible_fused_events: 2,
        eligible_action_events: 2,
        eligible_complete_windows: 1,
        fused_ece: Some(0.03),
        fused_brier: Some(0.18),
        benchmark_brier: BTreeMap::from([
            ("base_rate".into(), 0.25),
            ("poly_only".into(), 0.23),
            ("binance_only".into(), 0.21),
            ("logistic".into(), 0.20),
        ]),
        event_payoff_ev_ci_lower_r: Some(0.03),
        edge_vs_baseline_ci_lower_r: Some(0.01),
        positive_edge_window_ratio: Some(0.80),
        drift_detected: false,
    }
}

#[test]
fn calibration_requires_event_time_and_all_utc_sessions() {
    let mut state = CrossMarketFusionState::default();
    complete_calibration(&mut state);
    let report = apply_fusion_window(
        &mut state,
        &config(),
        &update(
            "calibration-3",
            FusionDataset::Calibration,
            &[("e3", 19 * 3_600_000)],
            None,
        ),
    )
    .expect("idempotent calibration report");

    assert_eq!(report.stage, FusionGovernanceStage::MarkovFrozen);
    assert!(report.blockers.is_empty());
    assert_eq!(state.calibration_events.len(), 4);
}

#[test]
fn missing_model_inputs_are_persisted_as_fusion_training_blockers() {
    let mut state = CrossMarketFusionState::default();

    let report = wait_for_fusion_training_inputs(
        &mut state,
        vec!["binance_fair_training_events_missing".to_string()],
    )
    .expect("missing training inputs are a waiting state, not a pipeline failure");

    assert_eq!(report.stage, FusionGovernanceStage::FusionTraining);
    assert_eq!(
        report.blockers,
        vec!["binance_fair_training_events_missing".to_string()]
    );
    assert!(!report.paper_eligible);
    assert!(!report.live_eligible);
}

#[test]
fn incomplete_event_phases_reject_the_entire_window() {
    let mut state = CrossMarketFusionState::default();
    let mut candidate = update(
        "incomplete",
        FusionDataset::Calibration,
        &[("e0", 0), ("e1", 600_000)],
        None,
    );
    candidate
        .observations
        .retain(|row| !(row.event_id == "e1" && row.phase == SamplePhase::M8));

    let error = apply_fusion_window(&mut state, &config(), &candidate)
        .expect_err("missing M8 must reject the window");

    assert!(error.to_string().contains("incomplete phases"));
    assert!(state.processed_windows.is_empty());
}

#[test]
fn future_review_enforces_all_probability_and_fixed_payoff_gates() {
    let mut state = CrossMarketFusionState::default();
    complete_calibration(&mut state);
    let first = apply_fusion_window(
        &mut state,
        &config(),
        &update(
            "validation-1",
            FusionDataset::FutureValidation,
            &[("v0", 30 * 3_600_000), ("v1", 31 * 3_600_000)],
            Some(passing_evidence()),
        ),
    )
    .unwrap();
    assert_eq!(first.stage, FusionGovernanceStage::FutureValidating);

    let mut qualified_evidence = passing_evidence();
    qualified_evidence.eligible_fused_events = 4;
    qualified_evidence.eligible_action_events = 4;
    qualified_evidence.eligible_complete_windows = 2;
    let qualified = apply_fusion_window(
        &mut state,
        &config(),
        &update(
            "validation-2",
            FusionDataset::FutureValidation,
            &[("v2", 32 * 3_600_000), ("v3", 33 * 3_600_000)],
            Some(qualified_evidence),
        ),
    )
    .unwrap();
    assert_eq!(qualified.stage, FusionGovernanceStage::QualifiedForReview);
    assert!(!qualified.paper_eligible);
    assert!(!qualified.live_eligible);

    let mut bad = passing_evidence();
    bad.fused_ece = Some(0.05);
    bad.fused_brier = Some(0.22);
    bad.event_payoff_ev_ci_lower_r = Some(-0.01);
    bad.edge_vs_baseline_ci_lower_r = Some(0.0);
    bad.positive_edge_window_ratio = Some(0.70);
    bad.eligible_fused_events = 4;
    bad.eligible_action_events = 4;
    bad.eligible_complete_windows = 2;
    let mut rejected_state = CrossMarketFusionState::default();
    complete_calibration(&mut rejected_state);
    apply_fusion_window(
        &mut rejected_state,
        &config(),
        &update(
            "validation-1",
            FusionDataset::FutureValidation,
            &[("v0", 30 * 3_600_000), ("v1", 31 * 3_600_000)],
            Some(passing_evidence()),
        ),
    )
    .unwrap();
    let rejected = apply_fusion_window(
        &mut rejected_state,
        &config(),
        &update(
            "validation-bad",
            FusionDataset::FutureValidation,
            &[("v2", 32 * 3_600_000), ("v3", 33 * 3_600_000)],
            Some(bad),
        ),
    )
    .unwrap();
    assert_eq!(rejected.stage, FusionGovernanceStage::RejectedByEvidence);
    assert!(rejected.blockers.iter().any(|value| value == "ece>0.0400"));
    assert!(
        rejected
            .blockers
            .iter()
            .any(|value| value == "fused_brier_not_better_than_logistic")
    );
    assert!(
        rejected
            .blockers
            .iter()
            .any(|value| value == "event_payoff_ev_ci_not_positive")
    );
}

#[test]
fn drift_blocks_review_immediately() {
    let mut state = CrossMarketFusionState::default();
    let mut evidence = passing_evidence();
    evidence.drift_detected = true;
    let report = apply_fusion_window(
        &mut state,
        &config(),
        &update(
            "drift",
            FusionDataset::FutureValidation,
            &[("v0", 0), ("v1", 600_000)],
            Some(evidence),
        ),
    )
    .unwrap();
    assert_eq!(report.stage, FusionGovernanceStage::DriftBlocked);
}

#[test]
fn version_binding_changes_the_state_hash() {
    let base = versions();
    let baseline = fusion_state_hash(&base);
    for changed in [
        FusionVersionBinding {
            markov_model_version: "markov-v2".into(),
            ..base.clone()
        },
        FusionVersionBinding {
            feature_version: "features-v2".into(),
            ..base.clone()
        },
        FusionVersionBinding {
            time_protocol_version: "time-v2".into(),
            ..base.clone()
        },
        FusionVersionBinding {
            payout_version: "payout-v2".into(),
            ..base.clone()
        },
        FusionVersionBinding {
            markout_schema_version: "markout-v2".into(),
            ..base.clone()
        },
    ] {
        assert_ne!(fusion_state_hash(&changed), baseline);
    }
}

#[test]
fn state_persistence_is_locked_atomic_and_window_updates_are_idempotent() {
    let root =
        std::env::temp_dir().join(format!("cross-market-fusion-state-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let state_path = root.join("state.json");
    let _lock = acquire_fusion_state_lock(&state_path).expect("first lock");
    assert!(acquire_fusion_state_lock(&state_path).is_err());

    let mut state = CrossMarketFusionState::default();
    let candidate = update(
        "calibration",
        FusionDataset::Calibration,
        &[("e0", 0), ("e1", 600_000)],
        None,
    );
    apply_fusion_window(&mut state, &config(), &candidate).unwrap();
    let before = state.clone();
    apply_fusion_window(&mut state, &config(), &candidate).unwrap();
    assert_eq!(state, before);
    persist_fusion_state_atomic(&state_path, &state).unwrap();
    assert_eq!(load_fusion_state(&state_path).unwrap(), state);
}

#[test]
fn finalized_window_hash_binds_expected_ids_and_validation_evidence() {
    let mut state = CrossMarketFusionState::default();
    complete_calibration(&mut state);
    let candidate = update(
        "validation-bound",
        FusionDataset::FutureValidation,
        &[("v0", 30 * 3_600_000), ("v1", 31 * 3_600_000)],
        Some(passing_evidence()),
    );
    apply_fusion_window(&mut state, &config(), &candidate).unwrap();

    let mut changed = candidate.clone();
    changed.evidence.as_mut().expect("evidence").fused_ece = Some(0.039);
    let error = apply_fusion_window(&mut state, &config(), &changed)
        .expect_err("changed finalized evidence must be rejected");

    assert!(error.to_string().contains("changed after finalization"));
}

#[test]
fn automatic_paper_or_live_registration_is_forbidden() {
    let mut unsafe_config = config();
    unsafe_config.auto_register_paper = true;
    unsafe_config.auto_register_live = true;
    let mut state = CrossMarketFusionState::default();
    let error = apply_fusion_window(
        &mut state,
        &unsafe_config,
        &update("unsafe", FusionDataset::Calibration, &[("e0", 0)], None),
    )
    .expect_err("automatic registration must be rejected");
    assert!(error.to_string().contains("automatic Paper or Live"));
}

#[test]
fn state_tracks_consumed_event_ids_without_overlap() {
    let mut state = CrossMarketFusionState::default();
    let first = update(
        "first",
        FusionDataset::Calibration,
        &[("e0", 0), ("e1", 600_000)],
        None,
    );
    apply_fusion_window(&mut state, &config(), &first).unwrap();
    let second = update(
        "second",
        FusionDataset::FutureValidation,
        &[("e1", 7_200_000), ("v0", 7_800_000)],
        Some(passing_evidence()),
    );
    let error = apply_fusion_window(&mut state, &config(), &second)
        .expect_err("calibration and future event IDs must be disjoint");
    assert!(error.to_string().contains("already consumed"));
    assert_eq!(
        state
            .calibration_events
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["e0".to_string(), "e1".to_string()])
    );
}
