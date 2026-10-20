//! Versioned deployment target: leaves the existing running OOS executable untouched.
fn main() -> anyhow::Result<()> {
    trading_research::continuous_trade_gate::live::cli::run()
}
