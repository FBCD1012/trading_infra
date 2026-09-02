use trading_research::btc_options::{
    analysis::{BtcOptionsPortraitV1, StrikeLiquidityNodeV1},
    ten_minute::{OptionsStructureBiasV1, derive_ten_minute_options_structure},
};

#[test]
fn scales_annualized_atm_iv_to_ten_minute_ranges() {
    let mut portrait = BtcOptionsPortraitV1::empty(10_000);
    portrait.underlying_price = Some(80_000.0);
    portrait.atm_iv = Some(0.50);
    portrait.strike_liquidity = vec![
        StrikeLiquidityNodeV1 {
            strike: 78_000.0,
            call_open_interest: 10.0,
            put_open_interest: 30.0,
            call_volume: 1.0,
            put_volume: 3.0,
            gamma_open_interest: 2.0,
        },
        StrikeLiquidityNodeV1 {
            strike: 82_000.0,
            call_open_interest: 90.0,
            put_open_interest: 20.0,
            call_volume: 9.0,
            put_volume: 2.0,
            gamma_open_interest: 8.0,
        },
    ];
    let structure = derive_ten_minute_options_structure(&portrait).unwrap();
    let expected_sigma = 80_000.0 * 0.50 * (10.0_f64 / (365.0 * 24.0 * 60.0)).sqrt();
    assert!((structure.sigma_move_10m - expected_sigma).abs() < 1e-9);
    assert!((structure.p50_half_width - expected_sigma * 0.67448975).abs() < 1e-6);
    assert_eq!(structure.oi_center_strike, Some(82_000.0));
    assert_eq!(structure.gamma_center_strike, Some(82_000.0));
    assert_eq!(structure.structure_bias, OptionsStructureBiasV1::AboveSpot);
}

#[test]
fn refuses_to_invent_ten_minute_structure_without_spot_or_iv() {
    assert!(derive_ten_minute_options_structure(&BtcOptionsPortraitV1::empty(10_000)).is_err());
}
