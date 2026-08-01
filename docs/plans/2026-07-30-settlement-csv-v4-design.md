# Settlement CSV v4 Naming Design

## Goal

Give every CSV owned by the six unified-settlement lanes a consistent `_v4.csv`
name, while starting the new v4 files empty and preserving all prior data in a
verified compressed archive.

## Scope

The active settlement-owned CSV set is:

- `logs/ten_minute_pricing_samples_v4.csv`
- `logs/ten_minute_pricing_markouts_v4.csv`
- `logs/poly_two_leg_samples_v4.csv`
- `logs/poly_two_leg_markouts_v4.csv`
- `logs/cross_market_probability_signals_v4.csv`
- `logs/alpha_context_markouts_v4.csv`
- `logs/alpha_paper_settlements_microstructure_v4.csv`
- `logs/microstructure_state_samples_v4.csv`
- `logs/microstructure_markouts_v4.csv`

Ten-minute pricing is already v4. The other seven active paths move to v4.
Polymarket raw probability tape, depth-delta tape, liquidity tape, shadow queue,
time-window, and other supporting research files are outside this naming change.

## Data Migration

Old active CSVs and settlement pending sidecars are archived, not renamed into
the new active paths. This prevents pre-reset samples from contaminating the
fresh v4 generation. The current SQLite settlement database is checkpointed,
validated, stopped at a process boundary, and stored in a verified `.tar.gz`.
A fresh database and fresh v4 CSVs are created by the next runtime start.

## Code and Configuration

Update production defaults, `config.yaml`, CLI defaults, operational scripts,
archive/reset tooling, tests, and current README references. File contents and
CSV schemas do not change; this is an active-path generation boundary, not a
column-schema migration. Compatibility writers continue using their existing
header checks and append semantics.

## Verification

- Search production/config/script/test sources for obsolete active CSV names.
- Run focused config, CLI, archive, and startup-script tests.
- Run shell/Python archive tests.
- Run `cargo fmt --check` and the full Rust test suite.
- Verify the archived bundle is readable.
- Start the runtime once and verify the fresh database plus all expected v4
  outputs are used without restoring old pending work.

