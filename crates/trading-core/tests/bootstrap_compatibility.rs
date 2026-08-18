use trading_core::bootstrap::{
    contiguous_block_mean_ci_lcg_interpolated, contiguous_block_mean_ci_xorshift,
    iid_mean_ci_lcg_floor_count, iid_mean_ci_lcg_round, iid_mean_ci_xorshift,
    iid_mean_ci_xorshift_star, iid_mean_difference_ci_lcg_floor_count,
};

#[test]
fn xorshift_iid_preserves_round_quantiles_and_edge_cases() {
    assert_eq!(iid_mean_ci_xorshift(&[], 20, 7), (None, None));
    assert_eq!(iid_mean_ci_xorshift(&[3.5], 20, 7), (Some(3.5), Some(3.5)));
    assert_eq!(
        iid_mean_ci_xorshift(&[1.0, 2.0, 7.0, 9.0], 200, 0x1234),
        (Some(1.25), Some(8.0))
    );
}

#[test]
fn lcg_iid_policies_preserve_historical_percentile_indexing() {
    let values = [1.0, 2.0, 7.0, 9.0];
    assert_eq!(
        iid_mean_ci_lcg_round(&values, 200, 0xd1b5_4a32_d192_ed03 ^ values.len() as u64),
        (Some(4.75), Some(4.75))
    );
    assert_eq!(
        iid_mean_ci_lcg_floor_count(&values, 200, 0x544d_5043_414e_4431),
        (Some(4.75), Some(4.75))
    );
    assert_eq!(
        iid_mean_difference_ci_lcg_floor_count(
            &[2.0, 4.0],
            &[1.0, 3.0],
            200,
            0x544d_5045_4447_4532,
        ),
        (Some(1.0), Some(1.0))
    );
}

#[test]
fn lcg_block_sampling_preserves_interpolated_quantiles() {
    assert_eq!(
        contiguous_block_mean_ci_lcg_interpolated(&[1.0, 2.0, 3.0, 8.0, 13.0], 200, 2, 0x55,),
        (1.4, 10.0)
    );
}

#[test]
fn xorshift_block_sampling_preserves_partial_final_block() {
    assert_eq!(
        contiguous_block_mean_ci_xorshift(&[1.0, 2.0, 3.0, 8.0, 13.0], 200, 2, 0x55),
        (1.4, 10.0)
    );
}

#[test]
fn xorshift_star_preserves_floor_ceil_interval_policy() {
    assert_eq!(
        iid_mean_ci_xorshift_star(&[1.0, 2.0, 7.0, 9.0], 200),
        (Some(1.25), Some(8.0))
    );
}
