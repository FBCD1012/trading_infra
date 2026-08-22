use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::crowd_entry::{
    forecast::ForecastDirection,
    monte_carlo::{MonteCarloEstimateV1, MonteCarloReadiness},
};

pub const CROWD_PROBABILITY_VERSION: &str = "crowd_entry_probability.v1";

const PROBABILITY_EPSILON: f64 = 1e-9;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CrowdProbabilitiesV1 {
    pub p_long: f64,
    pub p_short: f64,
    pub p_inactive: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ProbabilityDisposition {
    Long,
    Short,
    Unresolved,
}

impl CrowdProbabilitiesV1 {
    pub fn from_monte_carlo(estimate: &MonteCarloEstimateV1) -> anyhow::Result<Self> {
        ensure!(
            estimate.readiness == MonteCarloReadiness::Ready,
            "crowd probabilities require a ready Monte Carlo estimate"
        );
        Self::new(
            estimate
                .p_crowd_long
                .ok_or_else(|| anyhow::anyhow!("ready estimate is missing p_crowd_long"))?,
            estimate
                .p_crowd_short
                .ok_or_else(|| anyhow::anyhow!("ready estimate is missing p_crowd_short"))?,
            estimate
                .p_inactive
                .ok_or_else(|| anyhow::anyhow!("ready estimate is missing p_inactive"))?,
        )
    }

    pub fn new(p_long: f64, p_short: f64, p_inactive: f64) -> anyhow::Result<Self> {
        for probability in [p_long, p_short, p_inactive] {
            ensure!(
                probability.is_finite() && (0.0..=1.0).contains(&probability),
                "invalid crowd probability"
            );
        }
        let probabilities = Self {
            p_long,
            p_short,
            p_inactive,
        };
        ensure!(
            (probabilities.sum() - 1.0).abs() <= PROBABILITY_EPSILON,
            "crowd probabilities must sum to one"
        );
        Ok(probabilities)
    }

    pub fn sum(self) -> f64 {
        self.p_long + self.p_short + self.p_inactive
    }

    pub fn leading_direction(self) -> Option<ForecastDirection> {
        if self.p_long > self.p_short {
            Some(ForecastDirection::Long)
        } else if self.p_short > self.p_long {
            Some(ForecastDirection::Short)
        } else {
            None
        }
    }

    pub fn decide(
        self,
        minimum_probability: f64,
        minimum_gap: f64,
    ) -> anyhow::Result<ProbabilityDisposition> {
        ensure!(
            minimum_probability.is_finite() && (0.0..=1.0).contains(&minimum_probability),
            "invalid minimum crowd probability"
        );
        ensure!(
            minimum_gap.is_finite() && (0.0..=1.0).contains(&minimum_gap),
            "invalid minimum crowd probability gap"
        );
        let gap = (self.p_long - self.p_short).abs();
        if self.p_long >= minimum_probability && gap >= minimum_gap {
            Ok(ProbabilityDisposition::Long)
        } else if self.p_short >= minimum_probability && gap >= minimum_gap {
            Ok(ProbabilityDisposition::Short)
        } else {
            Ok(ProbabilityDisposition::Unresolved)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CrowdProbabilitiesV1, ProbabilityDisposition};
    use crate::crowd_entry::{
        forecast::ForecastDirection,
        monte_carlo::{MonteCarloEstimateV1, MonteCarloParameterSnapshotV1},
    };

    #[test]
    fn crowd_probabilities_are_conservative_and_sum_to_one() {
        let probabilities = CrowdProbabilitiesV1::new(0.64, 0.24, 0.12).unwrap();

        assert_eq!(
            probabilities.leading_direction(),
            Some(ForecastDirection::Long)
        );
        assert!((probabilities.sum() - 1.0).abs() < 1e-12);
    }

    #[test]
    fn probabilities_are_not_created_from_points() {
        assert!(CrowdProbabilitiesV1::new(0.80, 0.45, 0.0).is_err());
    }

    #[test]
    fn unresolved_probability_gap_has_no_direction() {
        let probabilities = CrowdProbabilitiesV1::new(0.46, 0.44, 0.10).unwrap();

        assert_eq!(
            probabilities.decide(0.55, 0.08).unwrap(),
            ProbabilityDisposition::Unresolved
        );
    }

    #[test]
    fn ready_monte_carlo_counts_are_the_only_probability_source() {
        let estimate = MonteCarloEstimateV1::ready(
            42,
            1_000,
            100.0,
            100.0,
            0.61,
            0.27,
            0.12,
            0.56,
            0.44,
            0.53,
            0.59,
            MonteCarloParameterSnapshotV1::default(),
        )
        .unwrap();

        let probabilities = CrowdProbabilitiesV1::from_monte_carlo(&estimate).unwrap();

        assert_eq!(
            probabilities,
            CrowdProbabilitiesV1::new(0.61, 0.27, 0.12).unwrap()
        );
    }
}
