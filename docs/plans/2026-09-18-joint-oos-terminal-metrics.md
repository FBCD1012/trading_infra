# Joint Future OOS terminal metrics

Approved scope: show cumulative metrics for the existing frozen `interactive_path` joint model. No training, probability changes, input admission changes, ledger changes or live process management.

1. Add failing display tests for authoritative report projection, empty/one-class samples, invalid metrics and model/protocol mismatch.
2. Render only `report.json`'s `metrics.interactive_path`; never recompute metrics in the display. Read once at startup and after new predictions or settlements. Display failures warn in background and show unavailable without terminating inference.
3. Keep existing prediction, settlement and countdown presentation. Trace remains background-only with the existing launcher.
4. Run display and research regression tests, build only the research joint binary, validate the frozen artifact without networking and verify the runtime/model/core identities are unchanged.

Acceptance: pending, flat and unavailable outcomes do not become scored samples; missing metrics do not become zero; one-class AUC remains unavailable; the CLI adds no per-tick report reads or extra metric calculation.

## Verification (2026-09-18)

- RED: new integration test failed with unresolved `evaluation_card` import before implementation.
- GREEN: 6 metrics display tests, including projection of the existing scorer's real output; 115 research library tests passed.
- 5 isolated launcher lifecycle tests and shell launcher configuration tests passed (fake processes only).
- 168 architecture boundary tests passed via direct `rustc --test` compilation to avoid replacing the root runtime binary.
- `cargo fmt --all -- --check`, `git diff --check` and `cargo check --workspace --all-targets` passed.
- Release `fixed_joint_probability_oos` built; frozen artifact `--validate-only` succeeded without creating an OOS output directory or fetching market data.
- Independent display-only code review found no blocking issues.
- Runtime binary SHA256 unchanged: `75f87dec1e6ab618dcf63a78dcb4dc2f2b529e25f1c7271f86194a8142c28302`.
- Core `fixed_joint_oos.rs` SHA256 unchanged: `0330f3e1f577f6dbb001445cefa0de913ccd00e907f190c7d5cbcf3d5eafebc8`.
- Frozen joint artifact SHA256 unchanged: `5ae59c796555cb8118b74a7617f21a84ce95887fc8dd518ee0053d0d4333ffa1`.
- New joint binary SHA256: `ca512690915da181b463f50f1a62f48f2f1ef31702206d54c8d3a95c960ae618`.

No real collector/inference processes were started or stopped. No commit, merge or push. Runtime terminal behavior against future live settlements remains an operator-run check after restart, not a claimed live validation result.
