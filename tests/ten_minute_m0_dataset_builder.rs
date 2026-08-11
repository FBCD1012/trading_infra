use trading_system::{
    alpha::{
        TenMinuteCrossMarketFeaturesV1, TenMinuteOrderBookFeaturesV1, TenMinutePricingContextV1,
    },
    research::ten_minute_m0_dataset::{
        M0CoreAdmissionConfigV1, M0CoreEvidenceV1, M0CorePayloadV1, M0CoreResultIdentityV1,
        M0CoreTaskV1, M0RejectionReasonV1, admit_m0_core_row,
    },
    types::TenMinuteBaseFeaturesV1,
};

const WINDOW_START_MS: i64 = 1_800_000_000_000;
const SAMPLE_TIME_MS: i64 = WINDOW_START_MS + 1_000;
const TARGET_MS: i64 = WINDOW_START_MS + 600_000;
const PROTOCOL: &str = "694568c23f3774be";

fn context() -> TenMinutePricingContextV1 {
    let mut base = TenMinuteBaseFeaturesV1::default();
    base.generated_at_ms = SAMPLE_TIME_MS;
    base.ready = true;
    base.blockers.clear();
    base.window_start_ms = WINDOW_START_MS;
    base.target_settlement_ms = TARGET_MS;
    base.strike_price = Some(65_000.0);
    base.current_price = Some(65_010.0);
    base.remaining_secs = 599;
    base.mfe_bps = Some(99.0);
    base.mae_bps = Some(-88.0);
    base.strike_cross_count = 7;
    base.z_to_strike = Some(0.1);
    base.remaining_volatility_bps = Some(8.0);

    let mut order_book = TenMinuteOrderBookFeaturesV1::default();
    order_book.generated_at_ms = SAMPLE_TIME_MS;
    order_book.ready = true;
    order_book.execution_grade = true;
    order_book.blockers.clear();

    let mut cross_market = TenMinuteCrossMarketFeaturesV1::default();
    cross_market.generated_at_ms = SAMPLE_TIME_MS;

    TenMinutePricingContextV1 {
        schema_version: "ten_minute_pricing_context.v1".to_string(),
        generated_at_ms: SAMPLE_TIME_MS,
        base,
        order_book,
        cross_market,
    }
}

fn config() -> M0CoreAdmissionConfigV1 {
    M0CoreAdmissionConfigV1 {
        expected_adapter_version: "ten_minute_pricing_adapter.v1".to_string(),
        expected_payload_version: "ten_minute_pricing_payload.v1".to_string(),
        expected_result_version: "ten_minute_pricing_result.v1".to_string(),
        expected_feature_version: "ten-minute-context-v4-anchor".to_string(),
        expected_protocol_hash: PROTOCOL.to_string(),
        expected_price_protocol: "first-post-boundary-agg-trade.v1".to_string(),
        sample_capture_max_delay_ms: 10_000,
        max_settlement_lag_ms: 5_000,
    }
}

fn task() -> M0CoreTaskV1 {
    M0CoreTaskV1 {
        settlement_id: "ten_minute_pricing:fixture-m0".to_string(),
        state: "acknowledged".to_string(),
        adapter_version: "ten_minute_pricing_adapter.v1".to_string(),
        payload_version: "ten_minute_pricing_payload.v1".to_string(),
        target_ts_ms: TARGET_MS,
        price_protocol: "first-post-boundary-agg-trade.v1".to_string(),
        payload: M0CorePayloadV1 {
            feature_version: "ten-minute-context-v4-anchor".to_string(),
            protocol_hash: PROTOCOL.to_string(),
            sample_id: "fixture-m0".to_string(),
            event_cluster_id: "fixture-event".to_string(),
            sample_time_ms: SAMPLE_TIME_MS,
            target_settlement_ms: TARGET_MS,
            entry_price: 65_010.0,
            strike_price: 65_000.0,
            raw_structural_up_probability: 0.55,
            context: context(),
        },
    }
}

fn evidence() -> M0CoreEvidenceV1 {
    M0CoreEvidenceV1 {
        source: "AggTradeLast".to_string(),
        target_ts_ms: TARGET_MS,
        actual_ts_ms: TARGET_MS + 200,
        price: 65_020.0,
        lag_ms: 200,
        timely: true,
    }
}

fn result() -> M0CoreResultIdentityV1 {
    M0CoreResultIdentityV1 {
        result_version: "ten_minute_pricing_result.v1".to_string(),
    }
}

#[test]
fn core_contract_admits_valid_row_and_scrubs_future_path_fields() {
    let row = admit_m0_core_row(task(), Some(evidence()), Some(result()), &config())
        .expect("valid M0 core row");

    assert_eq!(row.schema_version, "ten_minute_m0_core.v1");
    assert_eq!(row.sample_time_ms - row.window_start_ms, 1_000);
    assert_eq!(row.target_ms - row.window_start_ms, 600_000);
    assert_eq!(row.actual_up, 1.0);
    assert!(!row.flat);
    assert_eq!(row.settlement_source, "AggTradeLast");
    assert_eq!(row.feature_context.base.mfe_bps, None);
    assert_eq!(row.feature_context.base.mae_bps, None);
    assert_eq!(row.feature_context.base.strike_cross_count, 0);
}

#[test]
fn core_contract_rejection_reasons_have_stable_serialization() {
    let cases = [
        (M0RejectionReasonV1::LateSettlement, "\"late_settlement\""),
        (M0RejectionReasonV1::Unsettled, "\"unsettled\""),
        (M0RejectionReasonV1::NonM0, "\"non_m0\""),
        (M0RejectionReasonV1::CaptureDelay, "\"capture_delay\""),
        (M0RejectionReasonV1::DuplicateEvent, "\"duplicate_event\""),
        (
            M0RejectionReasonV1::ProtocolMismatch,
            "\"protocol_mismatch\"",
        ),
        (M0RejectionReasonV1::TargetMismatch, "\"target_mismatch\""),
        (M0RejectionReasonV1::ContextMismatch, "\"context_mismatch\""),
        (
            M0RejectionReasonV1::EvidenceMismatch,
            "\"evidence_mismatch\"",
        ),
        (M0RejectionReasonV1::ResultMismatch, "\"result_mismatch\""),
        (
            M0RejectionReasonV1::ContractConflict,
            "\"contract_conflict\"",
        ),
        (
            M0RejectionReasonV1::CsvReconciliationMismatch,
            "\"csv_reconciliation_mismatch\"",
        ),
        (M0RejectionReasonV1::FutureSource, "\"future_source\""),
    ];

    for (reason, expected) in cases {
        assert_eq!(serde_json::to_string(&reason).unwrap(), expected);
    }
}
