use trading_system::{
    config::{CrowdEntryForecastConfig, CrowdEntryJointPathMode},
    crowd_entry::{
        dual_shadow::{DualShadowCandidateV1, ShadowModelKindV1, ShadowProbabilityFreezeV1},
        joint_path_model::JointPathCalibrationStateV1,
        runtime_probability::{
            DualShadowRuntimeControllerV1, DualShadowRuntimeFrameV1, DualShadowRuntimeModelInputV1,
            validate_dual_shadow_sampling_config,
        },
        signal_lifecycle::LifecycleStateV1,
    },
};

#[test]
fn dual_sampling_is_opt_in_and_requires_pure_shadow_research_mode() {
    let defaults = CrowdEntryForecastConfig::default();
    assert!(!defaults.dual_shadow_sampling_enabled);
    validate_dual_shadow_sampling_config(&defaults).unwrap();

    let enabled = enabled_config();
    validate_dual_shadow_sampling_config(&enabled).unwrap();

    for invalid in [
        CrowdEntryForecastConfig {
            joint_path_mode: CrowdEntryJointPathMode::Formal,
            ..enabled.clone()
        },
        CrowdEntryForecastConfig {
            allow_paper: true,
            ..enabled.clone()
        },
        CrowdEntryForecastConfig {
            allow_live: true,
            ..enabled
        },
    ] {
        let error = validate_dual_shadow_sampling_config(&invalid).unwrap_err();
        assert!(error.to_string().contains("dual-shadow"));
    }
}

#[test]
fn rejected_v6_artifact_is_research_ready_and_same_frame_pair_never_releases_formal_signal() {
    let mut controller = DualShadowRuntimeControllerV1::new(&enabled_config(), None).unwrap();
    let legacy_state = LifecycleStateV1::Idle;

    let update = controller.observe(frame(10_000, 0.54, 0.63)).unwrap();

    assert_eq!(legacy_state, LifecycleStateV1::Idle);
    assert_eq!(update.state_update.new_model_freezes.len(), 2);
    let comparison = update.state_update.new_comparison.unwrap();
    assert_eq!(comparison.signal_ts_ms, 10_000);
    assert_eq!(comparison.v5.signal_ts_ms, comparison.v6.signal_ts_ms);
    assert_eq!(comparison.v5.p_up, 0.54);
    assert_eq!(comparison.v6.p_up, 0.63);
    assert!(update.evaluations.iter().any(|row| {
        row.model == ShadowModelKindV1::V6
            && row.artifact_state == Some(JointPathCalibrationStateV1::Rejected)
            && row.readiness == "ready"
    }));
    assert!(controller.state().v5_first_ready.is_some());
    assert!(controller.state().v6_first_ready.is_some());
}

#[test]
fn restart_restores_opportunity_before_the_next_snapshot_and_keeps_freezes_immutable() {
    let config = enabled_config();
    let mut original = DualShadowRuntimeControllerV1::new(&config, None).unwrap();
    original.observe(frame(10_000, 0.54, 0.63)).unwrap();
    let restored_state = original.state().clone();
    let first_v5: ShadowProbabilityFreezeV1 = restored_state.v5_first_ready.clone().unwrap();

    let mut restarted =
        DualShadowRuntimeControllerV1::new(&config, Some(restored_state.clone())).unwrap();
    assert_eq!(restarted.state(), &restored_state);
    let replay = restarted.observe(frame(15_000, 0.71, 0.29)).unwrap();

    assert!(replay.state_update.new_model_freezes.is_empty());
    assert!(replay.state_update.new_comparison.is_none());
    assert_eq!(restarted.state().v5_first_ready.as_ref(), Some(&first_v5));
}

fn enabled_config() -> CrowdEntryForecastConfig {
    CrowdEntryForecastConfig {
        joint_path_mode: CrowdEntryJointPathMode::Shadow,
        dual_shadow_sampling_enabled: true,
        dual_shadow_opportunity_ttl_secs: 60,
        dual_shadow_min_data_quality: 0.75,
        dual_shadow_max_evaluation_latency_ms: 2_000,
        allow_paper: false,
        allow_live: false,
        ..CrowdEntryForecastConfig::default()
    }
}

fn frame(observed_at_ms: i64, v5_p_up: f64, v6_p_up: f64) -> DualShadowRuntimeFrameV1 {
    DualShadowRuntimeFrameV1 {
        candidate: DualShadowCandidateV1 {
            episode_id: "sequence-1".to_owned(),
            symbol: "BTCUSDT".to_owned(),
            observed_at_ms,
            expires_at_ms: 70_000,
            trigger_price: 100_000.0,
        },
        v5: DualShadowRuntimeModelInputV1::ready(
            ShadowModelKindV1::V5,
            v5_p_up,
            Some(v5_p_up),
            Some("crowd_entry_mc.v5".to_owned()),
            None,
            40,
        ),
        v6: DualShadowRuntimeModelInputV1::ready(
            ShadowModelKindV1::V6,
            v6_p_up,
            None,
            Some("candidate-v6-rejected".to_owned()),
            Some(JointPathCalibrationStateV1::Rejected),
            55,
        ),
        session: "asia".to_owned(),
        volatility_bucket: "low".to_owned(),
        data_quality: 0.92,
        depth_behavior: None,
    }
}
