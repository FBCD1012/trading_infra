# Terminal Banner Design

## Goal

Give the paper-test launcher a large ASCII `BTC ALPHA PAPER` identity while removing internal warmup guidance from the default runtime screen.

## Design

- `scripts/lib/terminal_ui.sh` owns a fixed-width ASCII banner and color fallback.
- `start_alpha_paper_fast.sh` calls the banner once before network probing.
- The Rust startup summary keeps actual loaded counts but removes the advisory `99/60` sample-reference sentence.
- The trading-system engineering skill records that warmup thresholds are internal implementation details and should appear only in verbose diagnostics or when troubleshooting readiness.
- No strategy, warmup, feature, or execution behavior changes.
