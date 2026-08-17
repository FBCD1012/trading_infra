use std::ffi::OsStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CommandOwner {
    Runtime,
    Research,
    Operations,
    Unknown,
}

pub(super) fn command_owner(command: &OsStr) -> CommandOwner {
    let Some(command) = command.to_str() else {
        return CommandOwner::Unknown;
    };
    match command {
        "run"
        | "liquidity"
        | "liquidity-serve"
        | "polymarket-probability"
        | "crowd-entry-forecast"
        | "ten-minute-m0-probability" => CommandOwner::Runtime,
        "archive-generation" | "settlement-trace" | "settlement-check" | "settlement-maintain" => {
            CommandOwner::Operations
        }
        "crowd-entry-joint-path"
        | "crowd-entry-dual-shadow"
        | "cross-market-probability-report"
        | "ten-minute-pricing-report"
        | "ten-minute-m2"
        | "ten-minute-m4"
        | "ten-minute-path-risk"
        | "ten-minute-m0-train"
        | "ten-minute-m0-build-dataset"
        | "ten-minute-m0-build-lead5m-dataset"
        | "ten-minute-m0-lead5m-oos"
        | "poly-two-leg-report"
        | "cross-market-fusion-update"
        | "ten-minute-candidate-update"
        | "backtest"
        | "optimize"
        | "ruleset"
        | "risk-report"
        | "governance"
        | "slo"
        | "replay"
        | "ops-report"
        | "daily-report"
        | "microstructure-edge"
        | "microstructure-asof-reversal"
        | "microstructure-freeze-update"
        | "three-state-backtest"
        | "alpha-context-edge" => CommandOwner::Research,
        _ => CommandOwner::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_ownership_keeps_services_and_offline_operations_out_of_research() {
        assert_eq!(command_owner(OsStr::new("run")), CommandOwner::Runtime);
        assert_eq!(
            command_owner(OsStr::new("settlement-maintain")),
            CommandOwner::Operations
        );
        assert_eq!(
            command_owner(OsStr::new("ten-minute-m4")),
            CommandOwner::Research
        );
        assert_eq!(command_owner(OsStr::new("--help")), CommandOwner::Unknown);
    }
}
