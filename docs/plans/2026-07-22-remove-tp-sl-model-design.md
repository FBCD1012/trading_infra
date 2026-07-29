# Remove TP/SL Model Design

## Scope

The system researches fixed-expiry BTC event contracts with a 600-second settlement and a
`+0.8R/-1R` payoff. Remove the independent first-touch TP/SL simulator so it cannot be confused
with the event-contract strategy or its expectancy.

## Boundaries

- Remove the `trade_sim` library module, its CLI commands, ruleset modes, tests, and current README
  instructions.
- Remove first-touch settlement from staircase research labels and reports.
- Remove per-rule `risk_bps`, `payout_r`, and variable hold fields from Alpha signals and config.
- Store MFE/MAE only in bps; event P&L remains the fixed `event_result_r`.
- Keep fixed-horizon backtests, Alpha paper settlement, XPA research, and microstructure markouts.
- Keep MFE/MAE as bps path diagnostics only; they do not determine settlement.
- Keep Polymarket `target_price`, which is a contract strike rather than a take-profit price.
- Keep order-book labels that describe market participants' stop clusters; they are observations,
  not this system's exit model.
- Keep historical research documents as historical records.

## Verification

CLI parsing tests must reject the removed commands and modes. The full Rust test suite, formatting,
diff checks, and release build must pass after removal.
