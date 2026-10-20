use trading_research::{
    adaptive_near_research::prepare_rows,
    observable_depth_training::{DatasetRow, context_names},
};
#[test]
fn missing_replay_keeps_base_rows_and_duplicate_windows_fail() {
    let row = DatasetRow {
        window_start_ms: 600000,
        target_ms: 1200000,
        outcome: 0,
        base: 0.4,
        context: {
            let mut v = vec![0.; context_names().len()];
            v[0] = 0.4;
            v
        },
        depth: Some(vec![0.; 63]),
        depth_rejection: None,
    };
    let r = prepare_rows(&[row.clone()], &[]).unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].base.to_bits(), row.base.to_bits());
    assert!(r[0].depth.is_none());
    assert!(r[0].depth_rejection.is_some());
    let continuous =
        trading_research::adaptive_near_research::prepare_continuous_rows(&[row.clone()], &[])
            .unwrap();
    assert_eq!(continuous[0].base.to_bits(), row.base.to_bits());
    assert_eq!(continuous[0].context, row.context);
    assert!(continuous[0].depth.is_none());
    assert!(
        trading_research::adaptive_near_research::prepare_continuous_rows(
            &[row.clone(), row.clone()],
            &[]
        )
        .is_err()
    );
    assert!(prepare_rows(&[row.clone(), row], &[]).is_err());
}
