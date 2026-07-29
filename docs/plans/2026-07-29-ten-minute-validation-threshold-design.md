# Ten-Minute Future Validation Threshold Design

## Goal

Shorten the first clean v4 shadow-validation cycle without weakening the
research-only boundary or the statistical quality gates.

## Evidence Gates

- Future validation requires 144 independent ten-minute events collected after
  the frozen model cutoff. This is approximately 24 hours of continuous events
  and covers all three UTC market sessions.
- A sample-minute phase requires at least 36 actionable independent events.
- A phase is still blocked unless fair probability improves Brier score and log
  loss over the raw structural probability, ECE is at most 0.04, expectancy is
  positive, and the event-level bootstrap EV confidence-interval lower bound is
  positive.
- Passing remains research/shadow only. Paper and Live registration remain
  disabled and require explicit user approval.

## Configuration And Display

The Rust default and `config.yaml` use the same 144/36 thresholds. The dedicated
ten-minute CLI reads the validation target from `config.yaml`; it must not carry
an independent hard-coded target.

## Data Continuity

This is a governance-policy change, not a data-protocol change. Existing clean
v4 samples remain valid. A frozen candidate state must be rebuilt from the same
v4 CSV under the new governance hash; raw samples and markouts are not reset.

## Verification

- Config tests lock the default and checked-in values to 144/36.
- Script tests prove the display reads the configured target and does not
  hard-code the previous target.
- Candidate-state tests prove governance thresholds remain outside the data
  protocol hash.
