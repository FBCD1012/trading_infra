use trading_system::research::ten_minute_path_risk::{
    FrozenPathRiskModel, LinearPathHead, PathQuantileModel, PathRiskDatasetRow,
    PathRiskFirstSideModel, PathRiskLiveAnchor, PathRiskLiveLifecycle, PathRiskLiveSnapshot,
    PathRiskModelState, PathRiskPathPoint, PathRiskPhase, PathRiskPhaseModel, PathTouchCurveModel,
    advance_path_risk_runtime_event, initialize_path_risk_runtime_event,
    settle_path_risk_runtime_event,
};

#[test]
fn prediction_and_settlement_are_restart_idempotent() {
    let model = frozen_model();
    let mut event = initialize_path_risk_runtime_event(
        PathRiskLiveAnchor {
            window_id: "window-1".into(),
            anchor_sample_time_ms: 2_000_000_000_500,
            window_start_ms: 2_000_000_000_000,
            target_settlement_ms: 2_000_000_600_000,
        },
        &model,
    )
    .unwrap();
    let snapshots = vec![
        snapshot(2_000_000_119_500, "s120"),
        snapshot(2_000_000_179_500, "s180"),
    ];

    assert_eq!(
        advance_path_risk_runtime_event(
            &mut event,
            2_000_000_180_100,
            &snapshots,
            &model,
            2_000,
            5_000,
        )
        .unwrap(),
        2
    );
    assert_eq!(
        advance_path_risk_runtime_event(
            &mut event,
            2_000_000_181_000,
            &snapshots,
            &model,
            2_000,
            5_000,
        )
        .unwrap(),
        0
    );

    let rows = vec![
        settled_row(PathRiskPhase::Seconds120),
        settled_row(PathRiskPhase::Seconds180),
    ];
    assert_eq!(
        settle_path_risk_runtime_event(&mut event, &rows).unwrap(),
        2
    );
    assert_eq!(
        settle_path_risk_runtime_event(&mut event, &rows).unwrap(),
        0
    );
    assert!(event.phases.values().all(|phase| {
        phase.lifecycle == PathRiskLiveLifecycle::Settled
            && phase
                .prediction
                .as_ref()
                .is_some_and(|prediction| !prediction.actionable)
            && phase
                .settlement
                .as_ref()
                .is_some_and(|settlement| !settlement.actionable)
    }));
    assert!(!event.actionable);
}

#[test]
fn stale_or_low_quality_snapshot_fails_closed_after_grace() {
    let model = frozen_model();
    let mut event = initialize_path_risk_runtime_event(
        PathRiskLiveAnchor {
            window_id: "window-1".into(),
            anchor_sample_time_ms: 2_000_000_000_500,
            window_start_ms: 2_000_000_000_000,
            target_settlement_ms: 2_000_000_600_000,
        },
        &model,
    )
    .unwrap();
    let mut bad = snapshot(2_000_000_119_500, "bad");
    bad.high_confidence = false;

    advance_path_risk_runtime_event(&mut event, 2_000_000_126_000, &[bad], &model, 2_000, 5_000)
        .unwrap();
    let phase = &event.phases[&PathRiskPhase::Seconds120];
    assert_eq!(phase.lifecycle, PathRiskLiveLifecycle::NotEvaluable);
    assert_eq!(phase.reason.as_deref(), Some("snapshot_not_high_quality"));
    assert!(phase.prediction.is_none());
}

fn snapshot(sample_time_ms: i64, observation_id: &str) -> PathRiskLiveSnapshot {
    PathRiskLiveSnapshot {
        observation_id: observation_id.into(),
        sample_time_ms,
        price: 65_000.0,
        price_source: "AggTradeLast".into(),
        high_confidence: true,
        execution_grade: true,
        feature_values: vec![Some(0.5), None],
    }
}

fn settled_row(phase: PathRiskPhase) -> PathRiskDatasetRow {
    PathRiskDatasetRow {
        window_id: "window-1".into(),
        phase,
        window_start_ms: 2_000_000_000_000,
        observation_time_ms: 2_000_000_000_000 + phase.elapsed_ms() - 500,
        observation_id: match phase {
            PathRiskPhase::Seconds120 => "s120".into(),
            PathRiskPhase::Seconds180 => "s180".into(),
        },
        target_settlement_ms: 2_000_000_600_000,
        observation_price: 65_000.0,
        feature_names: vec!["return_60s".into(), "flow_decay".into()],
        feature_values: vec![Some(0.5), None],
        max_up_bps: 12.0,
        max_down_bps: 7.0,
        max_up_offset_ms: 80_000,
        max_down_offset_ms: 160_000,
        path_points: vec![
            PathRiskPathPoint {
                offset_ms: 0,
                return_bps: 0.0,
            },
            PathRiskPathPoint {
                offset_ms: 80_000,
                return_bps: 12.0,
            },
            PathRiskPathPoint {
                offset_ms: 160_000,
                return_bps: -7.0,
            },
        ],
        actionable: false,
    }
}

fn frozen_model() -> FrozenPathRiskModel {
    FrozenPathRiskModel {
        schema_version: "ten-minute-path-risk-model.v1".into(),
        model_version: "path-risk-test.v1".into(),
        training_cutoff_ms: 1_900_000_000_000,
        source_identity_sha256: "sha256:test".into(),
        phase_models: PathRiskPhase::ALL
            .into_iter()
            .map(|phase| phase_model(phase, 600_000 - phase.elapsed_ms()))
            .collect(),
        state: PathRiskModelState::CollectingOos,
        blockers: vec!["future OOS not complete".into()],
        actionable: false,
    }
}

fn phase_model(phase: PathRiskPhase, horizon_ms: i64) -> PathRiskPhaseModel {
    PathRiskPhaseModel {
        phase,
        horizon_ms,
        feature_names: vec!["return_60s".into(), "flow_decay".into()],
        feature_means: vec![0.0, 0.0],
        feature_scales: vec![1.0, 2.0],
        material_move_bps: 4.5,
        upper_excursion: quantiles(8.0, 12.0, 20.0),
        lower_excursion: quantiles(6.0, 10.0, 15.0),
        upper_time: quantiles(100_000.0, 200_000.0, 300_000.0),
        lower_time: quantiles(120_000.0, 240_000.0, 360_000.0),
        upper_touch: touch(),
        lower_touch: touch(),
        first_side: PathRiskFirstSideModel {
            upper: constant_head(0.0),
            lower: constant_head(1.0),
            neither: constant_head(-1.0),
        },
        actionable: false,
    }
}

fn quantiles(p50: f64, p80: f64, p95: f64) -> PathQuantileModel {
    PathQuantileModel {
        p50: constant_head(p50),
        p80: constant_head(p80),
        p95: constant_head(p95),
    }
}

fn touch() -> PathTouchCurveModel {
    PathTouchCurveModel {
        barriers_bps: vec![4.0, 8.0, 14.0],
        logit_heads: vec![constant_head(1.4), constant_head(0.2), constant_head(-1.0)],
    }
}

fn constant_head(intercept: f64) -> LinearPathHead {
    LinearPathHead {
        intercept,
        coefficients: vec![0.0; 4],
    }
}
