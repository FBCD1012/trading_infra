# Same-wall entry data repair implementation plan

## 1. Lock projector behavior with failing tests

- Add tests for isolated rejected-frame segmentation, no identity stitching, barrier metadata, prolonged barriers, epoch changes, and source restarts.
- Run the focused process projection tests and confirm the new cases fail before implementation.

## 2. Add projection v2

- Introduce explicit segment/barrier state in the streaming projector.
- Flush active episodes at each barrier.
- Permit a new segment only under the 2-second, same-identity certificate.
- Add gap observability to process features and version the projection protocol.
- Keep existing v1 parsing and outputs readable.

## 3. Recover legacy inline evidence safely

- Split file-size/record validation from the old aggregate point-count guard.
- Stream legacy frames through projection v2 without materializing a second unbounded copy.
- Preserve hard per-frame, file-size, clock, identity, and state-memory limits.
- Add corruption and oversized-input regression tests.

## 4. Build exact entry-plus-ten-minute pairs

- Reuse `rolling_entry_10m.v1` trade-reference selection and validation.
- Join eligible v2 process evidence to the first committed entry trade and first committed settlement trade.
- Persist full reference provenance and reject fixed-window labels.
- Add exact-boundary, late-reference, flat, ordering, and label-separation tests.

## 5. Publish an immutable recovery audit

- Write a new report with source counts, recovered counts by former rejection reason, remaining failures, dates, target coverage, and hashes.
- Do not rewrite old evidence or start model training.
- Compare recovered rows against original records and verify deterministic replay.

## 6. Verify

- Run focused wall-process and rolling-entry tests.
- Run `cargo fmt --all -- --check`.
- Run `cargo check --workspace --all-targets`.
- Run the affected crate test suite and audit the generated report.

