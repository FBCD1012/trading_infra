use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::features::{
    CandidateFeature, CandidateObservation, FrozenFeatureBins, build_distribution_profile,
};

const PSI_EPSILON: f64 = 1e-6;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DriftStatus {
    #[default]
    Stable,
    Watch,
    Drifted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DriftWindowSummary {
    pub window_id: String,
    pub max_psi: f64,
    pub feature_psi: BTreeMap<CandidateFeature, f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DriftAssessment {
    pub status: DriftStatus,
    pub recent_windows: Vec<DriftWindowSummary>,
}

pub fn build_drift_window_summary(
    window_id: &str,
    bins: &FrozenFeatureBins,
    observations: &[CandidateObservation],
) -> DriftWindowSummary {
    let current = build_distribution_profile(observations, &bins.numeric);
    let mut feature_psi = BTreeMap::new();
    for feature in CandidateFeature::ALL {
        let psi = if feature.is_categorical() {
            let expected = bins.profile.categorical.get(&feature);
            let actual = current.categorical.get(&feature);
            let mut levels = expected
                .into_iter()
                .flat_map(|profile| profile.level_counts.keys())
                .chain(
                    actual
                        .into_iter()
                        .flat_map(|profile| profile.level_counts.keys()),
                )
                .cloned()
                .collect::<Vec<_>>();
            levels.sort();
            levels.dedup();
            let mut expected_counts = levels
                .iter()
                .map(|level| {
                    expected
                        .and_then(|profile| profile.level_counts.get(level))
                        .copied()
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>();
            let mut actual_counts = levels
                .iter()
                .map(|level| {
                    actual
                        .and_then(|profile| profile.level_counts.get(level))
                        .copied()
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>();
            expected_counts.push(expected.map_or(0, |profile| profile.missing_count));
            actual_counts.push(actual.map_or(0, |profile| profile.missing_count));
            population_stability_index(&expected_counts, &actual_counts)
        } else {
            let expected = bins.profile.numeric.get(&feature);
            let actual = current.numeric.get(&feature);
            let mut expected_counts = expected
                .map_or([0; 3], |profile| profile.bucket_counts)
                .to_vec();
            let mut actual_counts = actual
                .map_or([0; 3], |profile| profile.bucket_counts)
                .to_vec();
            expected_counts.push(expected.map_or(0, |profile| profile.missing_count));
            actual_counts.push(actual.map_or(0, |profile| profile.missing_count));
            population_stability_index(&expected_counts, &actual_counts)
        };
        feature_psi.insert(feature, psi);
    }
    let max_psi = feature_psi.values().copied().fold(0.0_f64, f64::max);
    DriftWindowSummary {
        window_id: window_id.to_string(),
        max_psi,
        feature_psi,
    }
}

pub fn population_stability_index(expected: &[usize], actual: &[usize]) -> f64 {
    if expected.len() != actual.len() || expected.is_empty() {
        return f64::INFINITY;
    }
    let expected_total = expected.iter().sum::<usize>() as f64;
    let actual_total = actual.iter().sum::<usize>() as f64;
    if expected_total <= 0.0 || actual_total <= 0.0 {
        return f64::INFINITY;
    }
    let buckets = expected.len() as f64;
    expected
        .iter()
        .zip(actual)
        .map(|(expected, actual)| {
            let expected = (*expected as f64 / expected_total).max(PSI_EPSILON / buckets);
            let actual = (*actual as f64 / actual_total).max(PSI_EPSILON / buckets);
            (actual - expected) * (actual / expected).ln()
        })
        .sum()
}

pub fn update_drift_status(
    history: &[DriftWindowSummary],
    current: DriftWindowSummary,
    window_count: usize,
    watch_psi: f64,
    block_psi: f64,
) -> DriftAssessment {
    let window_count = window_count.max(1);
    let mut recent_windows = history.to_vec();
    recent_windows.push(current);
    if recent_windows.len() > window_count {
        recent_windows.drain(..recent_windows.len() - window_count);
    }
    let persistent_block = recent_windows.len() == window_count
        && recent_windows
            .iter()
            .all(|window| window.max_psi >= block_psi);
    let status = if persistent_block {
        DriftStatus::Drifted
    } else if recent_windows
        .last()
        .is_some_and(|window| window.max_psi >= watch_psi)
    {
        DriftStatus::Watch
    } else {
        DriftStatus::Stable
    };
    DriftAssessment {
        status,
        recent_windows,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::research::ten_minute_candidates::{
        drift::{
            DriftStatus, DriftWindowSummary, build_drift_window_summary,
            population_stability_index, update_drift_status,
        },
        features::{
            CandidateFeature, CandidateObservation, FeatureValue, FrozenFeatureBins,
            NumericTertile, build_distribution_profile,
        },
    };

    fn observation(id: usize, z: Option<f64>) -> CandidateObservation {
        let mut values = BTreeMap::from([(
            CandidateFeature::SampleMinute,
            FeatureValue::Category("M0".to_string()),
        )]);
        if let Some(z) = z {
            values.insert(CandidateFeature::ZToStrike, FeatureValue::Numeric(z));
        }
        CandidateObservation {
            sample_id: format!("sample-{id}"),
            event_cluster_id: format!("event-{id}"),
            sample_time_ms: id as i64 * 600_000,
            target_markout_ms: (id as i64 + 1) * 600_000,
            up_win: id % 2 == 0,
            flat: false,
            values,
        }
    }

    #[test]
    fn stable_distribution_has_near_zero_psi() {
        let psi = population_stability_index(&[100, 100, 100, 0], &[98, 101, 101, 0]);
        assert!(psi < 0.01);
    }

    #[test]
    fn missingness_shift_is_included_in_psi() {
        let psi = population_stability_index(&[100, 100, 100, 0], &[50, 50, 50, 150]);
        assert!(psi > 0.25);
    }

    #[test]
    fn window_summary_compares_frozen_buckets_and_missingness() {
        let numeric = BTreeMap::from([(
            CandidateFeature::ZToStrike,
            NumericTertile {
                low_upper: -0.5,
                mid_upper: 0.5,
            },
        )]);
        let calibration = (0..90)
            .map(|id| observation(id, Some([-1.0, 0.0, 1.0][id % 3])))
            .collect::<Vec<_>>();
        let bins = FrozenFeatureBins {
            schema_version: "ten-minute-candidate-bins.v2".to_string(),
            feature_version: "test".to_string(),
            calibrated_through_ms: 0,
            calibration_events: calibration.len(),
            profile: build_distribution_profile(&calibration, &numeric),
            numeric,
            bin_hash: "test".to_string(),
        };
        let current = (100..190)
            .map(|id| observation(id, (id < 110).then_some(1.0)))
            .collect::<Vec<_>>();

        let summary = build_drift_window_summary("w1", &bins, &current);

        assert!(
            summary.feature_psi[&CandidateFeature::ZToStrike] > 0.25,
            "missingness shift must be part of the feature PSI"
        );
        assert_eq!(
            summary.max_psi,
            summary.feature_psi[&CandidateFeature::ZToStrike]
        );
    }

    #[test]
    fn one_large_shift_is_watch_but_three_consecutive_shifts_are_drifted() {
        let window = |id: &str, psi: f64| DriftWindowSummary {
            window_id: id.to_string(),
            max_psi: psi,
            feature_psi: BTreeMap::new(),
        };
        let one = update_drift_status(&[], window("w1", 0.30), 3, 0.10, 0.25);
        assert_eq!(one.status, DriftStatus::Watch);
        let two = update_drift_status(&one.recent_windows, window("w2", 0.28), 3, 0.10, 0.25);
        assert_eq!(two.status, DriftStatus::Watch);
        let three = update_drift_status(&two.recent_windows, window("w3", 0.27), 3, 0.10, 0.25);
        assert_eq!(three.status, DriftStatus::Drifted);
        assert_eq!(three.recent_windows.len(), 3);
    }
}
