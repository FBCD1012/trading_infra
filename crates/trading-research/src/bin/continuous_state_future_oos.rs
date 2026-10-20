//! Compatibility component entrypoint. The operator uses the versioned filtered executable.
fn main() -> anyhow::Result<()> {
    trading_research::continuous_trade_gate::live::cli::run()
}
