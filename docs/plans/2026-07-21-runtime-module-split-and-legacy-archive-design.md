# Runtime Module Split And Legacy Archive Design

## Goal

Reduce the two most difficult runtime source files without changing trading behavior, and archive inactive legacy/v2 research data without touching active v3 or Polymarket collection files.

## Scope

### Polymarket probability collector

Keep `app::polymarket_probability` as the public boundary and split implementation details into focused child modules:

- `models`: Gamma responses, quote snapshots, tape rows, and small enums.
- `discovery`: slug construction, Gamma parsing, target classification, and asset merging.
- `rest`: REST priority, scheduling, batching, midpoint parsing, and fallback error classification.
- `persistence`: probability tape CSV flushing and atomic latest-snapshot/asset-registry writes.
- `tests`: move the existing embedded tests without changing assertions.

The parent module retains collector orchestration and the public `run_polymarket_probability_collector` entry point.

### Microstructure sample collector

Keep the collector lifecycle in `microstructure_samples/mod.rs` and split stable data responsibilities into:

- `models`: sample point, sample row, pending markout, and settled markout structures.
- `csv`: sample/markout schema serialization and shared CSV writes.
- `pending`: pending-path derivation, restore, and atomic checkpoint persistence.

Existing app-level microstructure tests remain the behavior contract.

### Legacy data archive

Only archive files whose names clearly identify inactive legacy or v2 schemas. Exclude every configured active output path and every file modified after the archive inventory begins. Create one verified `tar.gz`, a manifest containing original path/size/SHA-256, and an archive SHA-256 file. Delete source files only after archive listing and checksum verification succeed.

## Safety Constraints

- No Alpha rule, probability formula, settlement horizon, CSV header, config default, terminal output, or Live/Paper registration change.
- No active v3, Polymarket, decision, replay, SLO, pending, or current research file is archived.
- Refactoring is import/module movement only; focused tests run after each extraction and the full suite runs at the end.
- The archive operation is fail-closed: any changing source file, checksum mismatch, or unreadable archive aborts deletion.

## Success Criteria

- `polymarket_probability.rs` and `microstructure_samples.rs` become module roots with visibly smaller, single-purpose child files.
- Existing schemas and externally visible APIs remain unchanged.
- The full Rust and script test suite passes.
- Legacy/v2 sources are represented in a readable, checksummed archive and active files remain in place.
