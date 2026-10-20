# Wall visibility and evidence display repair

**Goal:** Fix the approved invisible-forming-wall bug and ambiguous trade/refill display without retraining, changing frozen weights, rewriting samples or operating live processes.

**Architecture:** Runtime owns lifecycle truth. Research checks visibility when selecting a wall, persists observed five-second trade evidence independently of wall presence, and renders saved evidence. Frozen feature names/encoding remain unchanged; undefined refill ratios are disclosed rather than interpreted as measured zero. Historical files remain readable and untouched.

## Execution checklist

1. Add failing runtime lifecycle and depth-engine tests for a one/two-update wall disappearing (including pending attribution, consumption and reappearance). Make visibility override the forming shortcut, retaining quality gates.
2. Add failing research selection tests for legacy forming records whose disappearance count exceeds reappearance count. Exclude these from active selection; retain historical fallback explicitly as historical. Do not let historical-only sides influence a current-wall expert.
3. Add failing CLI tests: distinguish passive bid/ask from aggressor direction, wall-specific execution from market volume, undefined refill from zero, historical/missing evidence from active facts. Persist independent five-second trade quantities at the causal phase cutoff; render without changing probabilities.
4. Version the active-wall evidence policy and use a fresh default OOS directory so repaired admission is not silently mixed with prior evidence. Preserve the frozen model and old directories. Test identity separation and launcher default.
5. Run focused red/green tests, affected package tests, formatting and workspace checks/tests. Build the runtime/OOS release binaries. Request an independent code review. Record actual results and any unrelated failures here; do not claim a live replay or restart occurred.

## Constraints

- No deterministic “ask wall = DOWN” rule; no trade-model retraining or promotion.
- No changes to archived records or the frozen 77-feature model encoding.
- A missing/invalid/withdrawn wall must not become a zero-pressure claim.
- If either captured phase contains a non-null historical-only side, reject the expert input and retain the original probability exactly. Do not mask historical objects to null: that would change the frozen training projection. Admitted inputs retain the exact original projection.
- Freeze display-only trade evidence separately from wall phases, including absent/stale/invalid wall-source cases. This does not add a trade expert or imply exchange-wide completeness.
- No automatic restart, stop, merge, push or cleanup of user data.

## Verification evidence (2026-10-04)

- Red/green reproduced the disappeared early candidate remaining `Forming`, old-source visible count incorrectly remaining one, ambiguous refill/trade display, missing independent flow, and historical-side feature masking. The corresponding tests now pass.
- `cargo test -p trading-research --lib --quiet`: 308 passed.
- `cargo test -p trading-runtime --lib --quiet`: 816 passed, 7 ignored.
- `python3 -m unittest scripts.tests.test_fixed_joint_probability_live`: 15 passed (including concurrent drain and new v6 default). Mock-process test took about 4.1 seconds for two concurrent three-second drains; this is not a measured live shutdown guarantee.
- `cargo fmt --all -- --check`, `git diff --check`, `cargo check --workspace --all-targets`, and launcher `bash -n`: passed.
- Independent review found a frozen-projection mismatch and trade evidence coupled to wall availability. Both were corrected, regression-tested and re-reviewed without further scoped findings.
- The initial full workspace run was stopped after three unrelated archive tests stalled in `lsof -FnPca`. Only the explicitly identified test tree was stopped. A sandboxed retry also hit local-listener `PermissionDenied`; the subsequent elevated `cargo test --workspace --quiet -- --skip archive_moves_generation_and_native_verifier_checks_every_member --skip archive_refuses_corrupt_sqlite_without_moving_anything --skip verifier_rejects_tarball_tampering` completed with exit 0. These exclusions and existing ignored tests are not a full unqualified workspace pass.
- `cargo build --release -p trading_system -p trading-research --bin trading_system --bin fixed_joint_probability_oos`: passed. Runtime binary SHA-256 `39da3928280f59ccb9b5879fc85cad4846cfc18b43864efad3a6c1d71da2c6b4`; OOS binary SHA-256 `654756165c5603a5a625b7a833de0d693e7e159e0c3ca195bf0b613331f82de8`.
- Frozen artifact SHA-256 remains `3ae4df9019e39b91e469ff5b4122e4f8edd4357271114dcb8809e8f804a41e4a` (`joint_active_wall_frozen_20261003_v1/model.json`).
- No historical OOS records were rewritten; no live collector was stopped or restarted. Default next launch uses `logs/active_wall_joint_future_oos_v6`, preserving v5 evidence.
