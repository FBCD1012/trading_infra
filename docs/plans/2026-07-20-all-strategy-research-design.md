# All-Strategy Realtime Research Design

## Goal

Evaluate every configured Alpha rule on each realtime scan, retain strict stage isolation, keep the order-book collector running, and continuously generate compressed ten-minute Alpha and two-hour microstructure reports.

## Runtime Model

- `Live` rules remain the only rules eligible for Live selection.
- `Paper` rules retain existing liquidity confirmation and paper settlement gates.
- `Research` rules join the shared candidate list so `AlphaContextSampleCollector` can persist their fixed 600-second outcomes.
- Research candidates cannot replace the selected Live/Paper Alpha merely because their score is higher.
- The liquidity and microstructure collectors continue unchanged.

## Session Automation

Add `scripts/start_all_strategy_research.sh` to supervise the clean realtime runtime and start two independent analyzers:

- all-Alpha report: `SELECTED_ONLY=0`, 600-second outcomes, refreshed after new settlements;
- microstructure report: contiguous two-hour forward windows, 600-second settlement delay.

Both analyzers reuse existing compressed JSON report writers and configured storage budgets. Ctrl-C stops the supervisor and both analyzers.

## Validation

- The all-stage registry contains every configured rule exactly once.
- Active signal selection remains limited to Live/Paper configuration.
- The launcher has valid Bash syntax and explicitly starts liquidity, Alpha, and microstructure research paths.
- Existing full test suite remains green.
