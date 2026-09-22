//! Offline event-time reconstructed RAW path candidate; never execution-grade.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use trading_core::path_structure_raw_v2::{
    PathStructureRawObservationV2 as Observation, PathStructureRawTrajectoryPointV2 as Point,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhaseRow {
    pub event_id: String,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub elapsed_seconds: i64,
    pub collector_protocol: String,
    pub collector_build_sha: String,
    pub features: Vec<f64>,
    pub up_bps: f64,
    pub down_bps: f64,
    pub actionable: bool,
}

pub fn split_cutoffs(windows: usize) -> Result<(usize, usize)> {
    ensure!(windows >= 300, "too few independent windows");
    Ok((windows * 60 / 100, windows * 80 / 100))
}

pub use trading_core::raw_path_features::FEATURE_NAMES;

pub fn phase_row(o: &Observation, points: &[Point], elapsed: i64) -> Result<PhaseRow> {
    ensure!([120, 180].contains(&elapsed), "unsupported phase");
    ensure!(points.len() == 601, "complete second grid required");
    for (i, p) in points.iter().enumerate() {
        p.validate()?;
        ensure!(
            p.event_id == o.event_id
                && p.second_ms == o.window_start_ms + i as i64 * 1000
                && p.valid
                && p.sequence_continuous,
            "invalid second grid"
        );
    }
    let features =
        trading_core::raw_path_features::prefix_features(o, &points[..=elapsed as usize], elapsed)?;
    let price = points[elapsed as usize].reference_price;
    let future = &points[elapsed as usize + 1..];
    let up = future
        .iter()
        .map(|p| (p.reference_price / price - 1.) * 10000.)
        .fold(0.0_f64, f64::max);
    let down = future
        .iter()
        .map(|p| (1. - p.reference_price / price) * 10000.)
        .fold(0.0_f64, f64::max);
    Ok(PhaseRow {
        event_id: o.event_id.clone(),
        window_start_ms: o.window_start_ms,
        target_settlement_ms: o.target_settlement_ms,
        elapsed_seconds: elapsed,
        collector_protocol: o.collector_protocol.clone(),
        collector_build_sha: o.collector_build_sha.clone(),
        features,
        up_bps: up,
        down_bps: down,
        actionable: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_split_has_two_embargoes_and_no_phase_leakage() {
        let (a, b) = split_cutoffs(857).unwrap();
        assert_eq!((a, b), (514, 685));
        assert_eq!((b - a - 1, 857 - b - 1), (170, 171));
        assert!(split_cutoffs(10).is_err());
    }
    fn fixture() -> (Observation, Vec<Point>) {
        let o = Observation {
            schema_version: "ten_minute_path_structure_raw.v2".into(),
            event_id: "test".into(),
            symbol: "BTCUSDT".into(),
            window_start_ms: 0,
            target_settlement_ms: 600000,
            observation_time_ms: 0,
            strike_price: 100.,
            source_as_of_ms: 0,
            source_age_ms: 0,
            source_sequence_continuous: true,
            config_hash: "test".into(),
            collector_protocol: "legacy-unversioned".into(),
            collector_build_sha: "legacy-unversioned".into(),
            actionable: false,
        };
        let points = (0..=600)
            .map(|i| Point {
                schema_version: o.schema_version.clone(),
                event_id: o.event_id.clone(),
                window_start_ms: 0,
                target_settlement_ms: 600000,
                second_ms: i * 1000,
                as_of_ms: i * 1000,
                reference_price: 100. + i as f64 / 10000.,
                signed_distance_to_strike_bps: i as f64 / 100.,
                aggressive_buy_notional: 10.,
                aggressive_sell_notional: 5.,
                trade_count: 2,
                max_trade_notional: 8.,
                source_age_ms: 0,
                sequence_continuous: true,
                valid: true,
                collector_protocol: o.collector_protocol.clone(),
                collector_build_sha: o.collector_build_sha.clone(),
                actionable: false,
            })
            .collect();
        (o, points)
    }
    #[test]
    fn future_prices_and_flows_do_not_enter_features() {
        let (o, mut p) = fixture();
        let before = phase_row(&o, &p, 120).unwrap();
        for point in &mut p[121..] {
            point.reference_price = 200.;
            point.aggressive_buy_notional = 1e9;
        }
        assert_eq!(before.features, phase_row(&o, &p, 120).unwrap().features);
    }
    #[test]
    fn past_peak_does_not_enter_remaining_excursion_label() {
        let (o, mut p) = fixture();
        p[10].reference_price = 200.;
        let row = phase_row(&o, &p, 120).unwrap();
        assert!(
            (row.up_bps - (p[600].reference_price / p[120].reference_price - 1.) * 10000.).abs()
                < 1e-8
        );
        assert_eq!(row.down_bps, 0.);
    }
    #[test]
    fn duplicate_seconds_are_rejected() {
        let (o, mut p) = fixture();
        p[10].second_ms = p[9].second_ms;
        assert!(phase_row(&o, &p, 120).is_err());
    }

    #[test]
    fn prefix_only_features_match_frozen_training_contract() {
        let (o, p) = fixture();
        for phase in [120, 180] {
            let actual =
                trading_core::raw_path_features::prefix_features(&o, &p[..=phase as usize], phase)
                    .unwrap();
            assert_eq!(actual, phase_row(&o, &p, phase).unwrap().features);
        }
    }
}
