use trading_core::historical_market::HistoricalAggTrade;
use trading_research::rolling_entry::{
    contracts::Outcome,
    historical::{HistoricalContextRow, reconstruct_row},
};

const START: i64 = 1_791_771_600_000;

fn agg(id: u64, time: i64, price: f64, aggressive_buy: bool) -> HistoricalAggTrade {
    HistoricalAggTrade {
        aggregate_id: id,
        price,
        quantity: 1.0,
        first_trade_id: id * 2,
        last_trade_id: id * 2,
        event_time_ms: time,
        aggressive_buy,
    }
}

#[test]
fn verified_history_reconstructs_entry_plus_ten_not_old_target() {
    let closed_end = START + 180_000;
    let mut trades = (0..20)
        .map(|minute| {
            agg(
                minute + 1,
                closed_end - (20 - minute as i64) * 60_000 + 1_000,
                100.0 + minute as f64 * 0.01,
                minute % 2 == 0,
            )
        })
        .collect::<Vec<_>>();
    trades.extend([
        agg(21, START + 180_900, 100.2, true),
        agg(22, START + 181_300, 100.3, true),
        agg(23, START + 600_000, 99.0, false),
        agg(24, START + 781_300, 101.0, true),
    ]);
    let row = reconstruct_row(
        &HistoricalContextRow {
            window_start_ms: START,
            fixed_window_probability: 0.3,
            fixed_context: vec![0.3, -1.0],
            provenance: "verified_archive".into(),
        },
        &trades,
    )
    .unwrap();

    assert_eq!(row.identity.entry.aggregate_trade_id, 22);
    assert_eq!(row.target.aggregate_trade_id, 24);
    assert_eq!(row.path.outcome, Outcome::Up);
    assert!(row.fixed_window_probability < 0.5);
}

#[test]
fn aggregate_id_gap_rejects_the_window() {
    let closed_end = START + 180_000;
    let mut trades = (0..20)
        .map(|minute| {
            agg(
                minute + 1,
                closed_end - (20 - minute as i64) * 60_000 + 1_000,
                100.0,
                true,
            )
        })
        .collect::<Vec<_>>();
    trades.extend([
        agg(22, START + 181_000, 100.0, true),
        agg(23, START + 781_000, 101.0, true),
    ]);
    assert!(
        reconstruct_row(
            &HistoricalContextRow {
                window_start_ms: START,
                fixed_window_probability: 0.5,
                fixed_context: vec![0.0],
                provenance: "gap".into(),
            },
            &trades,
        )
        .unwrap_err()
        .to_string()
        .contains("ROLLING_HISTORICAL_AGG_ID_GAP")
    );
}
