# Crowd Entry Frozen Display Design

## Goal

Preserve the complete Crowd Entry conclusion at formal freeze time and keep all later heartbeat summaries pinned to that frozen probability until settlement.

## Runtime behavior

- While observing, the heartbeat may show the latest structural probability.
- When a formal signal is released, print the existing full `[首次冻结]` contract card exactly once.
- While the lifecycle is `FormalFrozen`, heartbeat probabilities come from the formal signal snapshot, not from later evaluations.
- At the fixed ten-minute boundary, keep the existing full settlement output.
- Do not change Monte Carlo generation, probability gates, lifecycle transitions, or settlement semantics.

## Data flow

The lifecycle state is the source of truth after freeze. The heartbeat display first derives both probability and phase from the same lifecycle snapshot. The full freeze card is printed from the newly registered contract and its frozen input diagnostics.

## Verification

- A regression test must fail if production heartbeat wiring combines a frozen phase with a live probability.
- A regression test must fail if registering a formal contract does not produce the complete freeze card.
- Existing Crowd Entry display, runtime, calibration, and process tests must remain green.
