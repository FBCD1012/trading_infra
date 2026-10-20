# Collection Startup Mode Repair Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Allow the current continuous-depth launcher to escape inherited legacy default directories safely, and detect mode conflicts before starting market services.

**Architecture:** Preserve old ledgers and strict mode identity. The collection wrapper redirects only known legacy default paths inherited from the environment to the current v3 default; explicit output arguments and custom paths are preserved. The real collector performs a read-only mode preflight during `--validate-only`, and rechecks under its normal writer lock before creating metadata.

**Tech Stack:** Bash 3.2-compatible wrapper, Rust CLI, Python unittest fixtures using local disposable processes only.

---

## Approved repair and boundaries

User requested repair after the diagnosed Oct 8 00:37 startup used `logs/continuous_depth_collection_v2` (protocol v1) with the current protocol-v2 collector. Chosen repair follows the proposed new-directory solution; deleting/editing old identity files or merging different admission semantics is forbidden. No live start/stop, model changes, sample rewrites, Git merge/push. Work in the existing dirty feature checkout because the required collector/launcher work is uncommitted here; preserve unrelated changes.

Alternatives: only report earlier (still leaves stale environment trap); remove identity checking (invalid, mixes protocols). Use safe known-default routing plus early validation.

## Task 1 — reproduce before implementation

- Extend `scripts/tests/test_fixed_joint_probability_live.py` with known legacy environment vs explicit/custom output tests. Verify no old directory files change.
- Add `scripts/tests/test_fixed_joint_output_mode.py`: run the real binary in read-only validation mode against old, matching, malformed and absent mode metadata; assert existing output bytes unchanged and new output is not created.
- Run focused Python tests against the current release binary; expect old mode validation to incorrectly pass and inherited output to remain v2.

## Task 2 — focused repair

- `scripts/start_continuous_depth_collection_live.sh`: choose current default when the inherited value exactly matches a known old default (including trailing slash); explicit `--output-dir` wins, custom directories retain their paths. Emit one concise migration notice, none for help.
- `crates/trading-research/src/bin/fixed_joint_probability_oos.rs`: share mode identity construction; read-only output-mode check before `validate_only` success. Check again under writer lock before normal metadata creation. Report path, saved/requested mode and new-directory remedy.
- Preserve the existing model/source freshness and process ownership logic.

## Task 3 — verification

- Run new tests red/green, existing launcher/PTY tests, script syntax, changed-file formatting, `cargo check --workspace --all-targets -j2` and CLI tests. Build the release collector and rerun real-binary validation/PTY tests.
- Read-only code review per requesting-code-review skill. Verify immutable model SHA unchanged, no real service operations or sample edits. Record known baseline formatting/architecture failures separately (previous turn documented them).

## Results

## Implemented

- Wrapper preserves custom/explicit output directories, redirects only inherited exact legacy v1/v2 defaults (also one trailing slash) to v3, and emits one notice. Help remains quiet.
- Collector constructs the same mode identity before validation and normal startup. The read-only check rejects old/corrupt/unidentified ledgers before the launcher takes a session lease or probes/starts sources. It repeats the check under the writer lock; identity files are never overwritten to bypass compatibility.
- No live service start/stop, model change, old sample rewrite, merge or push was performed. The default v3 output still did not exist at the final read-only directory inspection.

## Verification

- RED: old real release binary accepted conflicting, corrupt and unidentified output metadata during `--validate-only` (3 expected failing subcases). Wrapper regression failed for inherited v1/v2/v2-with-slash while custom/explicit cases passed after resolving macOS `/var` path aliases in the assertion.
- GREEN: 33 launcher lifecycle tests passed, including automatic legacy-path selection, custom/explicit preservation, source ownership, repeated signals and parallel graceful cleanup.
- Real rebuilt release: 5 output-mode tests passed, including no source probes/session takeover on conflict, unchanged evidence, absent output left absent, and dynamic prediction vs collection identity separation. Existing local 503/PTY test passed: five-row redraw, one SIGINT exits within its 5-second assertion, terminal restored.
- `cargo test -p trading-research --bin fixed_joint_probability_oos -j2 --quiet`: 3 passed.
- `cargo check --workspace --all-targets -j2 --quiet`: passed.
- Release collector build passed. Bash 3.2.57 syntax checks for both launchers, shell configuration test, changed Rust formatting and tracked-file whitespace check passed.
- Independent read-only review found no blocking issues. Its optional dynamic-mode coverage suggestion was addressed; legacy wall-candidate combinations are not newly enumerated here.
- `cargo fmt --all -- --check` remains blocked only by the previously documented module-order difference in `crates/trading-research/src/lib.rs`; that unrelated file was not modified for this repair.
- Full `cargo test --workspace -j2 --quiet`: exited 101 at the architecture suite (166 passed, 2 failed). Both failures match the previously recorded baseline: `historical_dynamic_enhancement.rs` lacks unified observability initialization; direct console writes are 382 against the frozen 376 limit. They are outside this repair and were not modified. Remaining targets after that failure were not run by Cargo. Before that failure, research library passed 342/346 (4 ignored), runtime passed 833/840 (7 ignored), and continuous-depth collection integration passed all 22 tests. No claim of a fully green workspace.

SHA-256 after release build:

- Collector `target/release/fixed_joint_probability_oos`: `fd7a7c82b4a85a7fb5c2e0577542478cefa15ef6e37b8add19187676fa015f98`.
- Frozen model unchanged: `5ca31bea55b13ab6dd366abde02e911f7ba0e97bdcf42b16999affe6807812c9`.
- Market runtime release binary unchanged: `655e3cafb05e2c849864da17224cf2a2dc46ddd39fcdf60d6621f2fb9f74bcce`.
