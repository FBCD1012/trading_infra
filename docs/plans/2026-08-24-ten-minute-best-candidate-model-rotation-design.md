# Ten-minute Best-candidate Model Rotation Design

## Goal

Replace the active ten-minute M2/M3 frozen-model generation with the strongest reconstructed-pretraining candidates while preserving the old Future OOS generation intact and reversible.

## Candidate decision

The new generation enables only:

- `m2_z_only.v2`: the simpler M2 candidate, because its reconstructed walk-forward Brier score is slightly better than the momentum variant.
- `m3_distance_shadow.v2`: the primary candidate, because both the old Future OOS and reconstructed walk-forward evaluations produce AUC near 0.753.

`m2_z_momentum.v2` remains available in historical artifacts but is not loaded, predicted, reported, or counted by the new generation. Its momentum coefficient shrank materially in reconstructed training and it did not beat the pure M2-Z candidate.

## Generation boundary

The existing `logs/ten_minute_m2_future_oos_v2` directory is immutable historical evidence. The replacement initializes `logs/ten_minute_m2_future_oos_v3` with a new identity containing exactly the selected two model versions. Future predictions start from zero and cannot be appended to the old identity.

The external state, report, event, feature-ledger, and model JSON schemas remain unchanged. The directory generation changes, not the file protocol. This permits existing readers to continue working while preventing cross-model metric contamination.

## Runtime behavior

Future OOS and live-shadow code must derive the active candidate set from `identity.models`, not from `M2Candidate::ALL`. Identity validation accepts a non-empty, unique subset with one candidate per selected model, a common protocol hash, and at least one M2-phase candidate plus M3 for this deployment.

The launchers default to the v3 directory. The M4 launcher and compact display read the same v3 source so they cannot silently consume stale v2 predictions. Explicit environment variables and CLI path options continue to permit immediate rollback to v2.

## Safety and rollback

Before initialization, record SHA-256 hashes of all old and new model artifacts. Stop or verify absence of existing M2/M3 supervisors before changing the default active generation. Initialize v3 into an empty directory and verify that its identity contains the selected versions and excludes momentum. Never delete or rewrite v2.

Rollback consists of stopping the v3 supervisors and launching with `M2_OUTPUT_DIR`, `M2_OOS_OUTPUT_DIR`, and `M4_OOS_SOURCE_DIR` pointing to the preserved v2 directory.

## Validation

Tests must first prove that the current three-model-only implementation rejects the desired two-model identity. After implementation they must prove:

- two-candidate identity creation, persistence, reload, reporting, and scoring;
- live shadow loads and initializes only the identity-selected candidates;
- absent momentum files do not block v3 launchers;
- duplicate, empty, mismatched-protocol, and unexpected identity/model combinations still fail closed;
- launcher defaults consistently reference v3;
- existing three-candidate v2 fixtures and historical readers continue to pass.

This remains research-only and non-actionable. The rotation changes prediction behavior, not trade execution authority.
