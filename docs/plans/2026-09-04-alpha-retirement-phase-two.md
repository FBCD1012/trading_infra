# Alpha Retirement Phase Two Implementation Plan

**Goal:** Retire R2S-ST-FAR, default-disable R2S-HQ and S2C, preserve MSR and historical evidence.

**Architecture:** Keep historical AlphaRuleId values and shared features. Use the existing retirement predicate to reject config and registry admission. Preserve HQ/S2C implementations for explicit offline research. Do not restart services or replace running binaries.

**Tech Stack:** Rust, Cargo, YAML, SHA-256 archival manifest.

## Approved design

- Archive exact ST-FAR source, pre-change test context and Alpha configuration with checksums before removal from the module graph.
- Reject ST-FAR through all config layers and direct registry construction.
- Remove HQ/S2C from repository default stages; make config-free registry empty rather than silently selecting HQ. Explicit research registration remains available.
- Keep MSR in its existing paper stage. Do not alter shared indicators, models, data, pending settlements or unrelated dirty files.

## Tasks

1. Extend `tests/alpha_retirement.rs` with the new retired ID, default config and explicit research checks. Run `cargo test --test alpha_retirement` and record the expected failures.
2. Archive sources and tests under `docs/refactor/retired/2026-09-04-alpha-phase-two/`, preserving bytes and manifest checksums.
3. Update `alpha_rule.rs`, Alpha registry and module graph, and only the Alpha section of `config.yaml`.
4. Update obsolete execution tests: archive tests exclusive to retired ST-FAR; retain mixed tests with supported identities and explicit research fixtures. Test historical identity and archive integrity.
5. Run targeted Alpha/config tests, formatting and architecture checks; report remaining failures honestly. Do not merge, push or restart processes.
