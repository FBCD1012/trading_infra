use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum MarketGrade {
    #[serde(rename = "A+")]
    APlus,
    A,
    #[serde(rename = "A-")]
    AMinus,
    B,
    C,
    D,
}

impl MarketGrade {
    pub fn label(self) -> &'static str {
        match self {
            Self::APlus => "A+",
            Self::A => "A",
            Self::AMinus => "A-",
            Self::B => "B",
            Self::C => "C",
            Self::D => "D",
        }
    }

    pub fn is_a_tier(self) -> bool {
        self <= Self::AMinus
    }

    pub fn shows_key_levels(self) -> bool {
        self <= Self::B
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum KlineStructureBias {
    Long,
    Short,
    Range,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum KlineStructureSetup {
    None,
    LongSweepReclaim,
    ShortSweepRejection,
    LongContinuation,
    ShortContinuation,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum WavePattern {
    None,
    ThreePushPullbackLong,
    ThreePushPullbackShort,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SetupType {
    None,
    BreakdownRetestShort,
    BreakoutRetestLong,
    UpperSweepFailureShort,
    LowerSweepFailureLong,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct PriceZone {
    pub low: f64,
    pub high: f64,
}
