use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Variant {
    Base,
    Trade,
    Wall,
    TradeWall,
}
pub const FEATURE_PROTOCOL_V2: &str = "joint_microstructure_features.v2";

/// A stateless transform: absent=0, finite present distance>=0 maps to (0,1].
/// This is proximity, NOT bps. Preserve the legacy projection for v1 artifacts.
pub fn project_v2(row: &Value, variant: Variant, cutoff: i64) -> Result<(Vec<String>, Vec<f64>)> {
    proximity(project(row, variant, cutoff)?)
}
fn proximity((mut names, mut x): (Vec<String>, Vec<f64>)) -> Result<(Vec<String>, Vec<f64>)> {
    for i in 0..names.len() {
        if let Some(prefix) = names[i].strip_suffix("current_distance_bps") {
            let present = x[i - 1];
            ensure!(present == 0. || present == 1., "INVALID_WALL_PRESENCE");
            ensure!(x[i] >= 0., "NEGATIVE_WALL_DISTANCE");
            x[i] = if present == 0. { 0. } else { 1. / (1. + x[i]) };
            names[i] = format!("{prefix}proximity_score");
        }
    }
    Ok((names, x))
}

/// Paired full-evidence comparison: all variants share the same admissible rows.
/// These names describe the existing dataset v1 encoding; no expert probability
/// replaces a raw measurement and no outcome controls bid/ask orientation.
pub fn project(row: &Value, variant: Variant, cutoff: i64) -> Result<(Vec<String>, Vec<f64>)> {
    super::data::validate_dataset_row(row, cutoff)?;
    project_values(row, variant)
}

/// Same stateless Wall projection as training, without prices or outcome labels.
pub fn project_wall_online(phases: &Value) -> Result<(Vec<String>, Vec<f64>)> {
    ensure!(
        phases.as_array().is_some_and(|p| p.len() == 2),
        "PHASE_COUNT"
    );
    for i in 0..2 {
        ensure!(
            phases[i]["phase"].as_u64() == Some(if i == 0 { 120 } else { 180 }),
            "PHASE_ORDER"
        );
        for (key, width) in [
            ("direction", i + 1),
            ("path", if i == 0 { 6 } else { 9 }),
            ("wall", 30),
        ] {
            ensure!(
                phases[i][key].as_array().is_some_and(|a| a.len() == width
                    && a.iter().all(|x| x.as_f64().is_some_and(f64::is_finite))),
                "FEATURE_SHAPE"
            );
        }
        ensure!(
            phases[i]["direction"]
                .as_array()
                .unwrap()
                .iter()
                .all(|x| (0.0..=1.0).contains(&x.as_f64().unwrap())),
            "PROBABILITY_RANGE"
        );
    }
    ensure!(
        phases[0]["direction"][0] == phases[1]["direction"][0],
        "M2_IDENTITY"
    );
    proximity(project_values(
        &serde_json::json!({"phases":phases}),
        Variant::Wall,
    )?)
}
fn project_values(row: &Value, variant: Variant) -> Result<(Vec<String>, Vec<f64>)> {
    let p = &row["phases"];
    let mut names = vec!["m2_probability".into(), "m3_probability".into()];
    let mut x = vec![
        p[1]["direction"][0].as_f64().unwrap(),
        p[1]["direction"][1].as_f64().unwrap(),
    ];
    for (i, name) in trading_core::raw_joint_probability::PATH_FIELDS
        .iter()
        .enumerate()
    {
        names.push(format!("phase180_{name}"));
        x.push(p[1]["path"][i].as_f64().unwrap());
    }
    for (i, name) in [
        "up_p50", "up_p80", "up_p95", "down_p50", "down_p80", "down_p95",
    ]
    .iter()
    .enumerate()
    {
        names.push(format!("phase120_{name}_bps"));
        x.push(p[0]["path"][i].as_f64().unwrap());
    }
    if matches!(variant, Variant::Trade | Variant::TradeWall) {
        for (phase_index, phase) in [120, 180].iter().enumerate() {
            let mut i = 0;
            for horizon in [5000, 15000, 30000] {
                for field in [
                    "log_buy_quote",
                    "log_sell_quote",
                    "log_arrivals",
                    "log_max_quote",
                    "net_pressure_share",
                    "displacement_bps",
                    "path_length_bps",
                    "path_nonzero",
                    "displacement_over_path",
                ] {
                    names.push(format!("phase{phase}_trade_{horizon}ms_{field}"));
                    x.push(p[phase_index]["trade"][i].as_f64().unwrap());
                    i += 1;
                }
            }
        }
    }
    if matches!(variant, Variant::Wall | Variant::TradeWall) {
        for (phase_index, phase) in [120, 180].iter().enumerate() {
            let mut i = 0;
            for side in ["bid", "ask"] {
                for field in [
                    "present",
                    "current_distance_bps",
                    "peak_notional_usdt",
                    "cancellation_ratio",
                    "execution_ratio",
                    "refill_ratio",
                    "quantity_change_ratio",
                    "approach_bps",
                    "relative_distance_change_bps",
                    "confirmed_wall_count",
                    "absorbing_wall_count",
                    "near_1bps",
                    "refill_latency_known",
                    "refill_latency_ms",
                ] {
                    names.push(format!("phase{phase}_{side}_{field}"));
                    x.push(p[phase_index]["wall"][i].as_f64().unwrap());
                    i += 1;
                }
            }
            for field in ["both_walls_present", "bid_minus_ask_log_notional"] {
                names.push(format!("phase{phase}_{field}"));
                x.push(p[phase_index]["wall"][i].as_f64().unwrap());
                i += 1;
            }
        }
    }
    Ok((names, x))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn row() -> Value {
        json!({"window_start_ms":600000,"target_ms":1200000,"strike":100.,"terminal_price":101.,"outcome":0,
          "phases":[{"phase":120,"available_at_ms":720100,"direction":[0.4],"path":vec![1.;6],"trade":vec![1.;27],"wall":vec![1.;30]},
           {"phase":180,"available_at_ms":780100,"direction":[0.4,0.6],"path":vec![1.;9],"trade":vec![1.;27],"wall":vec![1.;30]}]})
    }
    #[test]
    fn wall_online_projection_needs_no_labels_and_matches_training() {
        let r = row();
        assert_eq!(
            project_wall_online(&r["phases"]).unwrap(),
            project_v2(&r, Variant::Wall, 1).unwrap()
        );
        let mut broken = r["phases"].clone();
        broken[0]["wall"] = serde_json::json!([]);
        assert!(project_wall_online(&broken).is_err());
    }
    #[test]
    fn absent_wall_is_not_a_zero_distance_wall_v2() {
        let mut absent = row();
        let mut near = row();
        let mut far = row();
        for phase in 0..2 {
            for offset in [0, 14] {
                absent["phases"][phase]["wall"][offset] = json!(0.);
                absent["phases"][phase]["wall"][offset + 1] = json!(0.);
                near["phases"][phase]["wall"][offset + 1] = json!(0.);
                far["phases"][phase]["wall"][offset + 1] = json!(100.);
            }
        }
        let (names, a) = project_v2(&absent, Variant::Wall, 1).unwrap();
        let (_, n) = project_v2(&near, Variant::Wall, 1).unwrap();
        let (_, f) = project_v2(&far, Variant::Wall, 1).unwrap();
        let ids = names
            .iter()
            .enumerate()
            .filter(|(_, s)| s.ends_with("proximity_score"))
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), 4);
        for i in ids {
            assert_eq!(a[i], 0.);
            assert_eq!(n[i], 1.);
            assert!(f[i] > 0. && f[i] < n[i]);
        }
        assert_eq!(
            project_v2(&absent, Variant::Base, 1).unwrap(),
            project(&absent, Variant::Base, 1).unwrap()
        );
        assert_eq!(
            project_v2(&near, Variant::Trade, 1).unwrap(),
            project(&near, Variant::Trade, 1).unwrap()
        );
        // Legacy projection is kept for existing immutable artifacts.
        assert_eq!(project(&absent, Variant::Wall, 1).unwrap().1[18], 0.);
        assert_eq!(project(&near, Variant::Wall, 1).unwrap().1[18], 0.);
    }
    #[test]
    fn v2_rejects_invalid_wall_presence_or_distance() {
        let mut r = row();
        r["phases"][0]["wall"][0] = json!(0.5);
        assert!(project_v2(&r, Variant::Wall, 1).is_err());
        r["phases"][0]["wall"][0] = json!(1.);
        r["phases"][0]["wall"][1] = json!(-1.);
        assert!(project_v2(&r, Variant::Wall, 1).is_err());
    }
    #[test]
    fn wall_changes_only_wall_variants() {
        let a = row();
        let mut b = a.clone();
        b["phases"][1]["wall"][2] = json!(900.);
        assert_ne!(
            project(&a, Variant::TradeWall, 1).unwrap(),
            project(&b, Variant::TradeWall, 1).unwrap()
        );
        assert_ne!(
            project(&a, Variant::Wall, 1).unwrap(),
            project(&b, Variant::Wall, 1).unwrap()
        );
        assert_eq!(
            project(&a, Variant::Trade, 1).unwrap(),
            project(&b, Variant::Trade, 1).unwrap()
        );
        assert_eq!(
            project(&a, Variant::Base, 1).unwrap(),
            project(&b, Variant::Base, 1).unwrap()
        );
    }
    #[test]
    fn probability_inputs_are_uncompressed_and_labels_never_enter() {
        let a = row();
        let (names, x) = project(&a, Variant::TradeWall, 1).unwrap();
        assert_eq!(&names[..2], &["m2_probability", "m3_probability"]);
        assert_eq!(&x[..2], &[0.4, 0.6]);
        assert_eq!(x.len(), 131);
        assert_eq!(names.len(), x.len());
        assert_eq!(
            names
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            x.len()
        );
        let mut b = a.clone();
        b["outcome"] = json!(1);
        b["terminal_price"] = json!(99.);
        assert_eq!(
            project(&a, Variant::TradeWall, 1).unwrap(),
            project(&b, Variant::TradeWall, 1).unwrap()
        );
    }
    #[test]
    fn feature_schema_is_checked_before_projection() {
        let mut a = row();
        a["phases"][1]["trade"] = json!([]);
        assert!(project(&a, Variant::Trade, 1).is_err());
    }
}
