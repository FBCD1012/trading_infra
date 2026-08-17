use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M4PhaseStructure {
    Shared,
    PhaseIntercept,
    PhaseInterceptZSlope,
}

impl M4PhaseStructure {
    pub const ALL: [Self; 3] = [
        Self::Shared,
        Self::PhaseIntercept,
        Self::PhaseInterceptZSlope,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::PhaseIntercept => "phase_intercept",
            Self::PhaseInterceptZSlope => "phase_intercept_z_slope",
        }
    }

    pub const fn active_feature_indices(self) -> &'static [usize] {
        match self {
            Self::Shared => &[0, 1, 5],
            Self::PhaseIntercept => &[0, 1, 2, 5],
            Self::PhaseInterceptZSlope => &[0, 1, 2, 3, 5],
        }
    }
}
