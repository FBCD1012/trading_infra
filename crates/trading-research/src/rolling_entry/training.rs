use super::{
    dataset::{candle_feature_names, timeline_feature_names, RollingEntryRowV1, FEATURE_PROTOCOL},
    model::{
        binary_up, core_features, depth_features, up_label, DepthEnhancement,
        ProbabilityCalibration, RollingEntryModelV1, MODEL_PROTOCOL,
    },
};
use crate::{
    dynamic_wall_gate::{DynamicGate, GateRow},
    joint_microstructure_rebuild::model::Model as TreeEnsemble,
};
use anyhow::{ensure, Result};
use std::collections::BTreeSet;

pub fn fit(
    source_identity: &str,
    rows: &[RollingEntryRowV1],
    cutoff_ms: i64,
    min_leaf: usize,
) -> Result<RollingEntryModelV1> {
    ensure!(
        !source_identity.is_empty() && cutoff_ms > 0 && min_leaf > 0,
        "ROLLING_FIT_ARGUMENTS"
    );
    let mut eligible = rows
        .iter()
        .filter(|row| row.target.event_time_ms <= cutoff_ms && up_label(row).is_some())
        .collect::<Vec<_>>();
    eligible.sort_by_key(|row| row.identity.window_start_ms);
    let mut windows = BTreeSet::new();
    ensure!(
        eligible.len() >= 4 * min_leaf
            && eligible.iter().all(|row| {
                row.feature_protocol == FEATURE_PROTOCOL
                    && row.identity.target_ms == row.identity.entry.event_time_ms + 600_000
                    && windows.insert(row.identity.window_start_ms)
            }),
        "ROLLING_INSUFFICIENT_OR_INVALID_ROWS"
    );
    let context_width = eligible[0].fixed_context.len();
    let timeline_width = timeline_feature_names().len();
    let candle_width = candle_feature_names().len();
    ensure!(
        eligible.iter().all(|row| {
            row.fixed_context.len() == context_width
                && row.timeline_features.len() == timeline_width
                && row.candle_features.len() == candle_width
                && row.timeline_features.iter().all(|value| value.is_finite())
                && row.candle_features.iter().all(|value| value.is_finite())
        }),
        "ROLLING_CONTEXT_WIDTH"
    );

    let depth_count = eligible.iter().filter(|row| row.depth.is_some()).count();
    let can_fit_depth = depth_count >= 4 * min_leaf;
    let split = if can_fit_depth {
        (eligible.len() * 2 / 3).max(2 * min_leaf)
    } else {
        eligible.len()
    };
    ensure!(split <= eligible.len(), "ROLLING_FIT_SPLIT");
    let fit_rows = &eligible[..split];
    let core_x = fit_rows
        .iter()
        .map(|row| core_features(&row.features()))
        .collect::<Vec<_>>();
    let y = fit_rows
        .iter()
        .map(|row| up_label(row).expect("filtered"))
        .collect::<Vec<_>>();
    let rolling_core = TreeEnsemble::fit(&core_x, &y, 2, 48, min_leaf)?;
    let prior_up = y.iter().filter(|&&label| label == 0).count() as f64 / y.len() as f64;

    let mut depth_feature_names = vec![];
    let depth_enhancement = if can_fit_depth && split < eligible.len() {
        let depth_width = eligible
            .iter()
            .find_map(|row| row.depth.as_ref().map(Vec::len))
            .expect("depth count checked");
        ensure!(
            depth_width > 0
                && eligible.iter().all(|row| row
                    .depth
                    .as_ref()
                    .is_none_or(|depth| depth.len() == depth_width)),
            "ROLLING_DEPTH_WIDTH"
        );
        let depth_fit = fit_rows
            .iter()
            .filter(|row| row.depth.is_some())
            .copied()
            .collect::<Vec<_>>();
        ensure!(depth_fit.len() >= 2 * min_leaf, "ROLLING_DEPTH_FIT_ROWS");
        let depth_x = depth_fit
            .iter()
            .map(|row| depth_features(&row.features()).expect("eligible"))
            .collect::<Vec<_>>();
        let depth_y = depth_fit
            .iter()
            .map(|row| up_label(row).expect("filtered"))
            .collect::<Vec<_>>();
        let depth_model = TreeEnsemble::fit(&depth_x, &depth_y, 2, 48, min_leaf)?;
        let mut gate_rows = Vec::new();
        for row in &eligible[split..] {
            let features = row.features();
            let Some(depth) = features.depth.as_ref() else {
                continue;
            };
            let core = binary_up(&rolling_core, &core_features(&features))?;
            let depth_input = depth_features(&features)
                .ok_or_else(|| anyhow::anyhow!("ROLLING_DEPTH_GATE_INPUT"))?;
            let expert = binary_up(&depth_model, &depth_input)?;
            gate_rows.push(GateRow {
                x: vec![
                    core,
                    expert - core,
                    depth[0],
                    features.pre_entry_displacement_bps,
                ],
                base: core,
                expert,
                actual_up: up_label(row) == Some(0),
            });
        }
        ensure!(!gate_rows.is_empty(), "ROLLING_DEPTH_GATE_ROWS");
        depth_feature_names = (0..depth_width)
            .map(|index| format!("continuous_depth_{index}"))
            .collect();
        Some(DepthEnhancement {
            model: depth_model,
            gate: DynamicGate::fit(&gate_rows, 1, min_leaf, 0.01)?,
            depth_width,
        })
    } else {
        None
    };

    let mut feature_names = vec!["fixed_window_probability".into()];
    feature_names.extend((0..context_width).map(|index| format!("fixed_context_{index}")));
    feature_names.extend(timeline_feature_names());
    feature_names.extend(candle_feature_names());
    feature_names.extend(
        [
            "pre_entry_displacement_bps",
            "pre_entry_range_bps",
            "distance_from_observed_high_bps",
            "distance_from_observed_low_bps",
        ]
        .map(str::to_string),
    );
    Ok(RollingEntryModelV1 {
        protocol: MODEL_PROTOCOL.into(),
        feature_protocol: FEATURE_PROTOCOL.into(),
        source_identity: source_identity.into(),
        trained_through_ms: cutoff_ms,
        feature_names,
        depth_feature_names,
        rolling_core,
        depth_enhancement,
        calibration: ProbabilityCalibration::identity(prior_up),
        actionable: false,
    })
}
