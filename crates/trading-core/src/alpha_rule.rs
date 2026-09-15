use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AlphaRuleId {
    E3rLong,
    E3rLongPbConfirm,
    E3rShort,
    E3rShortPbConfirm,
    R2lHqPbDeep,
    R2lHqPbDeepConfirm,
    R2lHqStUpper,
    R2lPbDeep,
    R2lStFar,
    MsrRevLong,
    R2sHq,
    R2sStFar,
    S2cShortOiDepthCvd,
    SseLongCont,
    SseShortBreak,
}

impl AlphaRuleId {
    /// Retired runtime rules remain valid historical identities.
    pub const fn is_retired(self) -> bool {
        match self {
            Self::E3rLong
            | Self::E3rLongPbConfirm
            | Self::E3rShort
            | Self::E3rShortPbConfirm
            | Self::R2lHqPbDeep
            | Self::R2lHqPbDeepConfirm
            | Self::R2lHqStUpper
            | Self::R2lPbDeep
            | Self::R2lStFar
            | Self::SseLongCont
            | Self::SseShortBreak
            | Self::R2sStFar => true,
            Self::MsrRevLong | Self::R2sHq | Self::S2cShortOiDepthCvd => false,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::E3rLong => "E3R-LONG",
            Self::E3rLongPbConfirm => "E3R-LONG-PB-CONFIRM",
            Self::E3rShort => "E3R-SHORT",
            Self::E3rShortPbConfirm => "E3R-SHORT-PB-CONFIRM",
            Self::R2lHqPbDeep => "R2L-HQ-PB-DEEP",
            Self::R2lHqPbDeepConfirm => "R2L-HQ-PB-DEEP-CONFIRM",
            Self::R2lHqStUpper => "R2L-HQ-ST-UPPER",
            Self::R2lPbDeep => "R2L-PB-DEEP",
            Self::R2lStFar => "R2L-ST-FAR",
            Self::MsrRevLong => "MSR-REV-LONG",
            Self::R2sHq => "R2S-HQ",
            Self::R2sStFar => "R2S-ST-FAR",
            Self::S2cShortOiDepthCvd => "S2C-SHORT-OI-DEPTH-CVD",
            Self::SseLongCont => "SSE-LONG-CONT",
            Self::SseShortBreak => "SSE-SHORT-BREAK",
        }
    }

    pub fn default_order() -> [Self; 15] {
        [
            Self::E3rLong,
            Self::E3rLongPbConfirm,
            Self::E3rShort,
            Self::E3rShortPbConfirm,
            Self::R2lHqPbDeep,
            Self::R2lHqPbDeepConfirm,
            Self::R2lHqStUpper,
            Self::R2lPbDeep,
            Self::R2lStFar,
            Self::MsrRevLong,
            Self::R2sHq,
            Self::R2sStFar,
            Self::S2cShortOiDepthCvd,
            Self::SseLongCont,
            Self::SseShortBreak,
        ]
    }
}

impl fmt::Display for AlphaRuleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

impl FromStr for AlphaRuleId {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let normalized = value.trim().to_ascii_uppercase();
        match normalized.as_str() {
            "E3R-LONG" | "E3R_LONG" => Ok(Self::E3rLong),
            "E3R-LONG-PB-CONFIRM" | "E3R_LONG_PB_CONFIRM" => Ok(Self::E3rLongPbConfirm),
            "E3R-SHORT" | "E3R_SHORT" => Ok(Self::E3rShort),
            "E3R-SHORT-PB-CONFIRM" | "E3R_SHORT_PB_CONFIRM" => Ok(Self::E3rShortPbConfirm),
            "R2L-HQ-PB-DEEP" | "R2L_HQ_PB_DEEP" => Ok(Self::R2lHqPbDeep),
            "R2L-HQ-PB-DEEP-CONFIRM" | "R2L_HQ_PB_DEEP_CONFIRM" => Ok(Self::R2lHqPbDeepConfirm),
            "R2L-HQ-ST-UPPER" | "R2L_HQ_ST_UPPER" => Ok(Self::R2lHqStUpper),
            "R2L-PB-DEEP" | "R2L_PB_DEEP" => Ok(Self::R2lPbDeep),
            "R2L-ST-FAR" | "R2L_ST_FAR" => Ok(Self::R2lStFar),
            "MSR-REV-LONG" | "MSR_REV_LONG" => Ok(Self::MsrRevLong),
            "R2S-HQ" | "R2S_HQ" => Ok(Self::R2sHq),
            "R2S-ST-FAR" | "R2S_ST_FAR" => Ok(Self::R2sStFar),
            "S2C-SHORT-OI-DEPTH-CVD" | "S2C_SHORT_OI_DEPTH_CVD" => Ok(Self::S2cShortOiDepthCvd),
            "SSE-LONG-CONT" | "SSE_LONG_CONT" => Ok(Self::SseLongCont),
            "SSE-SHORT-BREAK" | "SSE_SHORT_BREAK" => Ok(Self::SseShortBreak),
            _ => Err(format!("unknown alpha rule id: {value}")),
        }
    }
}
