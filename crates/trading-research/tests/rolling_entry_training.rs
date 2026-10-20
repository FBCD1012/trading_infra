use trading_research::rolling_entry::{
    contracts::{Outcome, TradeReference},
    dataset::{
        FrozenRollingContext, RollingEntryRowV1, build_row, candle_feature_names,
        timeline_feature_names,
    },
    model::{MODEL_PROTOCOL, RollingEntryModelV1},
    training::fit,
};

fn trade(id: i64, time: i64, price: f64) -> TradeReference {
    TradeReference {
        aggregate_trade_id: id,
        event_time_ms: time,
        received_at_ms: time + 5,
        price,
        quantity: 1.0,
        buyer_is_maker: id % 2 == 0,
    }
}

fn row(index: i64, with_depth: bool) -> RollingEntryRowV1 {
    let start = 1_791_771_600_000 + index * 600_000;
    let up = index % 2 == 0;
    let entry = if up { 101.0 } else { 99.0 };
    let target = if up { 102.0 } else { 98.0 };
    let depth = with_depth.then(|| vec![if up { 12.0 } else { 2.0 }, index as f64]);
    let closed_end = start + 180_000;
    let mut trades = (0..20)
        .map(|minute| {
            let progress = minute as f64 / 20.0;
            let direction = if up { 1.0 } else { -1.0 };
            trade(
                index * 100 + minute,
                closed_end - (20 - minute) * 60_000 + 1_000,
                100.0 + direction * progress,
            )
        })
        .collect::<Vec<_>>();
    trades.extend([
        trade(index * 100 + 90, start + 181_000, entry),
        trade(index * 100 + 91, start + 781_000, target),
    ]);
    build_row(
        FrozenRollingContext {
            window_start_ms: start,
            feature_as_of_ms: start + 181_000,
            fixed_window_probability: 0.2,
            fixed_context: vec![0.2, 0.4, 0.3],
            depth_rejection: depth.is_none().then(|| "NO_DEPTH".into()),
            depth,
            strike_price: 100.0,
            observed_high: 102.0,
            observed_low: 98.0,
            trade_history_contiguous_from_ms: closed_end - 20 * 60_000,
            provenance: "synthetic_fixture".into(),
        },
        &trades,
    )
    .unwrap()
}

fn training_rows(with_depth: bool) -> Vec<RollingEntryRowV1> {
    (0..90).map(|index| row(index, with_depth)).collect()
}

#[test]
fn rolling_probability_is_fitted_to_rolling_label_not_fixed_probability() {
    let rows = training_rows(false);
    let cutoff = rows.last().unwrap().target.event_time_ms;
    let model = fit("fixture-source", &rows, cutoff, 5).unwrap();
    let up = model
        .predict("fixture-source", &row(92, false).features())
        .unwrap();
    let down = model
        .predict("fixture-source", &row(91, false).features())
        .unwrap();

    assert_eq!(row(92, false).path.outcome, Outcome::Up);
    assert!(up.probability > down.probability);
    assert_ne!(up.probability.to_bits(), 0.2_f64.to_bits());
}

#[test]
fn missing_depth_falls_back_bit_for_bit_to_rolling_core() {
    let rows = training_rows(true);
    let cutoff = rows.last().unwrap().target.event_time_ms;
    let model = fit("fixture-source", &rows, cutoff, 5).unwrap();
    let mut future = row(91, true);
    future.depth = None;
    future.depth_rejection = Some("NO_DEPTH".into());
    let prediction = model.predict("fixture-source", &future.features()).unwrap();

    assert_eq!(
        prediction.probability.to_bits(),
        prediction.core_probability.to_bits()
    );
    assert_eq!(prediction.weight, 0.0);
    assert_eq!(prediction.route, "ROLLING_CORE_NO_DEPTH");
}

#[test]
fn eligible_depth_changes_probability_only_by_fitted_blend() {
    let rows = training_rows(true);
    let cutoff = rows.last().unwrap().target.event_time_ms;
    let model = fit("fixture-source", &rows, cutoff, 5).unwrap();
    let prediction = model
        .predict("fixture-source", &row(91, true).features())
        .unwrap();
    let expert = prediction.depth_probability.unwrap();
    let expected =
        prediction.core_probability + prediction.weight * (expert - prediction.core_probability);

    assert!((prediction.probability - expected).abs() < 1e-12);
    assert!((0.0..=1.0).contains(&prediction.weight));
}

#[test]
fn model_rejects_identity_protocol_cutoff_and_target_mismatch() {
    let rows = training_rows(false);
    let cutoff = rows.last().unwrap().target.event_time_ms;
    let model = fit("fixture-source", &rows, cutoff, 5).unwrap();
    assert!(
        model
            .predict("wrong-source", &row(91, false).features())
            .is_err()
    );
    assert!(
        model
            .predict("fixture-source", &row(1, false).features())
            .is_err()
    );

    let mut wrong_target = row(91, false);
    wrong_target.identity.target_ms += 1;
    assert!(
        model
            .predict("fixture-source", &wrong_target.features())
            .is_err()
    );

    let mut wrong_protocol = serde_json::to_value(&model).unwrap();
    wrong_protocol["protocol"] = "wrong".into();
    let wrong: RollingEntryModelV1 = serde_json::from_value(wrong_protocol).unwrap();
    assert!(
        wrong
            .predict("fixture-source", &row(91, false).features())
            .is_err()
    );
    assert_eq!(model.protocol, MODEL_PROTOCOL);
}

#[test]
fn deterministic_fit_is_byte_identical_and_never_actionable() {
    let rows = training_rows(true);
    let cutoff = rows.last().unwrap().target.event_time_ms;
    let first = fit("fixture-source", &rows, cutoff, 5).unwrap();
    let second = fit("fixture-source", &rows, cutoff, 5).unwrap();
    assert_eq!(
        serde_json::to_vec(&first).unwrap(),
        serde_json::to_vec(&second).unwrap()
    );
    assert!(!first.actionable);
    assert!(
        first
            .feature_names
            .contains(&"micro_180s_efficiency".into())
    );
    assert!(
        first
            .feature_names
            .contains(&"regime_20m_path_efficiency".into())
    );
    assert_eq!(
        first.feature_names.len(),
        1 + 3 + timeline_feature_names().len() + candle_feature_names().len() + 4
    );
}
