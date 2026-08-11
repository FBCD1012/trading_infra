use trading_system::{
    alpha::{
        TenMinuteCrossMarketFeaturesV1, TenMinuteOrderBookFeaturesV1,
        TenMinutePricingContextV1,
    },
    research::{
        ten_minute_m0_probability::build_m0_dataset,
        ten_minute_pricing::{LoadedTenMinutePricingMarkouts, PricingMarkoutRecord},
    },
    types::TenMinuteBaseFeaturesV1,
};

const WINDOW_START_MS: i64 = 1_800_000_000_000;
const PROTOCOL: &str = "sha256:m0-source-protocol";

fn record(event: &str, sample_minute: i64, sample_offset_ms: i64) -> PricingMarkoutRecord {
    let sample_time_ms = WINDOW_START_MS + sample_minute * 60_000 + sample_offset_ms;
    let target_markout_ms = WINDOW_START_MS + 600_000;
    let mut base = TenMinuteBaseFeaturesV1::default();
    base.generated_at_ms = sample_time_ms;
    base.ready = true;
    base.blockers.clear();
    base.window_start_ms = WINDOW_START_MS;
    base.target_settlement_ms = target_markout_ms;
    base.strike_price = Some(65_000.0);
    base.current_price = Some(65_010.0);
    base.remaining_secs = (target_markout_ms - sample_time_ms) / 1_000;
    base.mfe_bps = Some(99.0);
    base.mae_bps = Some(-88.0);
    base.strike_cross_count = 7;
    base.z_to_strike = Some(0.1);
    let mut order_book = TenMinuteOrderBookFeaturesV1::default();
    order_book.generated_at_ms = sample_time_ms;
    order_book.ready = true;
    order_book.execution_grade = true;
    order_book.blockers.clear();
    let mut cross_market = TenMinuteCrossMarketFeaturesV1::default();
    cross_market.generated_at_ms = sample_time_ms;

    PricingMarkoutRecord {
        sample_id: format!("{event}-m{sample_minute}-{sample_offset_ms}"),
        feature_version: Some("ten-minute-context-v4-anchor".to_string()),
        protocol_hash: Some(PROTOCOL.to_string()),
        settlement_price_source: Some("AggTradeLast".to_string()),
        event_cluster_id: event.to_string(),
        sample_time_ms,
        target_markout_ms,
        up_probability: 0.55,
        raw_structural_up_probability: Some(0.55),
        fair_up_probability: None,
        up_win: true,
        flat: false,
        up_result_r: 0.8,
        calibrated: false,
        shadow_actionable: false,
        context: Some(TenMinutePricingContextV1 {
            schema_version: "ten_minute_pricing_context.v1".to_string(),
            generated_at_ms: sample_time_ms,
            base,
            order_book,
            cross_market,
        }),
    }
}

fn loaded(records: Vec<PricingMarkoutRecord>) -> LoadedTenMinutePricingMarkouts {
    LoadedTenMinutePricingMarkouts {
        input_rows: records.len() + 2,
        accepted: records,
        rejected_legacy_schema: 0,
        rejected_late: 2,
        rejected_incomplete: 0,
        rejected_inconsistent_contract: 0,
        rejected_protocol_mismatch: 0,
        rejected_settlement_source: 0,
    }
}

#[test]
fn admits_one_timely_m0_row_per_event_and_audits_rejections() {
    let mut wrong_protocol = record("wrong-protocol", 0, 0);
    wrong_protocol.protocol_hash = Some("sha256:other".to_string());
    let mut missing_context = record("missing-context", 0, 0);
    missing_context.context = None;
    let source = loaded(vec![
        record("accepted", 0, 0),
        record("accepted", 0, 5_000),
        record("late-capture", 0, 10_001),
        record("m3", 3, 0),
        wrong_protocol,
        missing_context,
    ]);

    let dataset = build_m0_dataset(&source, PROTOCOL, 10_000).expect("M0 dataset");

    assert_eq!(dataset.events.len(), 1);
    assert_eq!(dataset.events[0].event_cluster_id, "accepted");
    assert_eq!(dataset.events[0].sample_minute, 0);
    assert_eq!(dataset.summary.rejected_duplicate_event, 1);
    assert_eq!(dataset.summary.rejected_capture_delay, 1);
    assert_eq!(dataset.summary.rejected_non_m0, 1);
    assert_eq!(dataset.summary.rejected_protocol_mismatch, 1);
    assert_eq!(dataset.summary.rejected_missing_context, 1);
    assert_eq!(dataset.summary.rejected_late, 2);
}

#[test]
fn separates_training_label_and_removes_path_outcomes_from_feature_context() {
    let source = loaded(vec![record("event", 0, 0)]);

    let dataset = build_m0_dataset(&source, PROTOCOL, 10_000).expect("M0 dataset");
    let event = &dataset.events[0];

    assert!(event.up_win);
    assert!(!event.flat);
    assert_eq!(event.up_result_r, 0.8);
    assert_eq!(event.feature_context.base.mfe_bps, None);
    assert_eq!(event.feature_context.base.mae_bps, None);
    assert_eq!(event.feature_context.base.strike_cross_count, 0);
    assert_eq!(event.feature_context.generated_at_ms, event.sample_time_ms);
}

#[test]
fn rejects_context_whose_contract_or_asof_clock_disagrees_with_record() {
    let mut inconsistent = record("inconsistent", 0, 0);
    inconsistent
        .context
        .as_mut()
        .unwrap()
        .base
        .target_settlement_ms += 60_000;
    let source = loaded(vec![inconsistent]);

    let dataset = build_m0_dataset(&source, PROTOCOL, 10_000).expect("M0 dataset");

    assert!(dataset.events.is_empty());
    assert_eq!(dataset.summary.rejected_inconsistent_context, 1);
}
