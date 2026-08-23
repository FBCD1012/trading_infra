use trading_system::crowd_entry::dual_shadow_archive::{
    ArchivedDualShadowRuntimeStateV1, CrowdEntryDualShadowSettlementPayloadV1,
    CrowdEntryDualShadowSettlementResultV1, DUAL_SHADOW_RUNTIME_STATE_SCHEMA_VERSION,
    DUAL_SHADOW_SETTLEMENT_SCHEMA_VERSION, DUAL_SHADOW_STATE_VERSION, DualShadowEvaluationRecordV1,
    DualShadowSettlementRecordV1, DualShadowStateV1, ShadowModelKindV1, ShadowProbabilityFreezeV1,
};

#[test]
fn historical_dual_shadow_runtime_state_remains_readable() {
    let raw = format!(
        r#"{{
          "schema_version":"{DUAL_SHADOW_RUNTIME_STATE_SCHEMA_VERSION}",
          "state":{{
            "schema_version":"{DUAL_SHADOW_STATE_VERSION}",
            "opportunity":null,
            "v5_first_ready":null,
            "v6_first_ready":null,
            "comparison":null
          }}
        }}"#
    );

    let archived: ArchivedDualShadowRuntimeStateV1 = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        archived.schema_version,
        DUAL_SHADOW_RUNTIME_STATE_SCHEMA_VERSION
    );
    assert_eq!(archived.state, DualShadowStateV1::default());
}

#[test]
fn historical_dual_shadow_rows_and_settlement_envelopes_remain_readable() {
    let evaluation = DualShadowEvaluationRecordV1 {
        evaluation_id: "evaluation-1".to_owned(),
        opportunity_id: "opportunity-1".to_owned(),
        episode_id: "episode-1".to_owned(),
        model: ShadowModelKindV1::V6,
        observed_at_ms: 1_700_000_000_000,
        readiness: "ready".to_owned(),
        blockers: Vec::new(),
        artifact_id: Some("artifact-1".to_owned()),
        artifact_state: None,
        raw_p_up: Some(0.61),
        calibrated_p_up: Some(0.58),
        evaluation_latency_ms: 12,
        session: "us".to_owned(),
        volatility_bucket: "low".to_owned(),
        data_quality: 0.9,
        depth_behavior: None,
    };
    let encoded = serde_json::to_string(&evaluation).unwrap();
    assert_eq!(
        serde_json::from_str::<DualShadowEvaluationRecordV1>(&encoded).unwrap(),
        evaluation
    );

    let freeze = ShadowProbabilityFreezeV1 {
        freeze_id: "freeze-1".to_owned(),
        settlement_id: "settlement-1".to_owned(),
        opportunity_id: "opportunity-1".to_owned(),
        model: ShadowModelKindV1::V5,
        signal_ts_ms: 1_700_000_000_000,
        target_ts_ms: 1_700_000_600_000,
        trigger_price: 64_000.0,
        p_up: 0.54,
    };
    let payload = CrowdEntryDualShadowSettlementPayloadV1::FirstReady { freeze };
    let encoded = serde_json::to_string(&payload).unwrap();
    assert_eq!(
        serde_json::from_str::<CrowdEntryDualShadowSettlementPayloadV1>(&encoded).unwrap(),
        payload
    );

    let result = CrowdEntryDualShadowSettlementResultV1 {
        schema_version: DUAL_SHADOW_SETTLEMENT_SCHEMA_VERSION.to_owned(),
        result_version: "crowd_entry_dual_shadow_result.v1".to_owned(),
        record: DualShadowSettlementRecordV1 {
            settlement_id: "settlement-1".to_owned(),
            opportunity_id: "opportunity-1".to_owned(),
            freeze_kind: "first_ready".to_owned(),
            signal_ts_ms: 1_700_000_000_000,
            target_ts_ms: 1_700_000_600_000,
            actual_ts_ms: 1_700_000_600_100,
            lag_ms: 100,
            timely: true,
            trigger_price: 64_000.0,
            settlement_price: 64_100.0,
            actual_up: Some(true),
            v5_p_up: Some(0.54),
            v6_p_up: None,
            v5_brier: Some(0.2116),
            v6_brier: None,
            price_protocol: "first-post-boundary-agg-trade.v1".to_owned(),
        },
    };
    let encoded = serde_json::to_string(&result).unwrap();
    assert_eq!(
        serde_json::from_str::<CrowdEntryDualShadowSettlementResultV1>(&encoded).unwrap(),
        result
    );
}
