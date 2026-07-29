# Prioritize Ten-Minute Governance Design

## Problem

`watch_microstructure_edge.sh` runs the 72-hour as-of reversal report before
the ten-minute candidate governance update. The as-of report can run for tens
of minutes, leaving valid future model samples in CSV while the persisted
validation state remains stale.

## Decision

Keep the watcher sequential, but execute the ten-minute candidate governance
update immediately after the forward edge report and before the as-of reversal
report. Preserve the existing failure isolation: a candidate update failure is
logged and the watcher continues.

This change does not modify pricing features, model calibration, settlement
semantics, Alpha rules, or Paper/Live registration.

## Verification

Add a source-order regression test that requires the candidate governance block
to appear before the as-of report block. Run the focused script tests, Bash
syntax validation, formatting checks, and the full Rust test suite.
