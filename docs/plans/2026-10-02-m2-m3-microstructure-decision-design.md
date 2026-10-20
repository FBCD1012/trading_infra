# M2/M3 with trade and wall evidence: decision-model redesign

Status: concrete design for review. No training, live promotion, or execution is implied by this document. Settlement-clock clarification is pending: the existing implementation uses T0 to T0+600 seconds and strike P(T0); a contract entered at t and held to t+600 seconds needs different labels and refitted direction heads.

## Objective

Improve M2/M3's eventual contract decisions with contemporaneous trade, wall and Path evidence. The previous special-signal ensembles estimate event-relative recovery and do not answer this objective. Their existing probabilities cannot be inserted as aligned contract probabilities. Their raw feature definitions, fitting machinery and audit tools remain reusable.

## Architecture alternatives

1. A single tree model on all raw inputs is the simplest benchmark, but does not preserve the separate trade/wall model comparison requested by the user.
2. Recommended: temporally cross-fitted trade and wall experts, followed by a phase-specific tree ensemble using their outputs, M2/M3 probabilities and Path evidence. All direction heads share the same contract outcome and strike. A few prespecified raw context variables may bypass the expert bottleneck; evaluate this as a controlled ablation.
3. A learned mixture gate over independently fitted experts adds parameters and can collapse onto one expert. Defer it until the simpler stack has sufficient temporal evidence.

## Common label and causal input

Subject to the clock clarification, maintain the existing fixed-window contract identity (symbol, T0, settlement time, strike, settlement protocol). Outcome is UP/DOWN/FLAT using Core's price-equality tolerance. Preserve FLAT rows because EventContractPayoff currently makes flat a loss for either chosen direction. Do not use event-recovery labels or event time +600 settlements as substitutes.

For each eligible contract create phase-120 and phase-180 snapshots. All inputs must have source time, receive time and availability time at or before the real decision deadline. Historical exchange timestamps alone establish reconstructed availability, not exact live availability. Market discontinuities and missing walls remain explicit. No absence of a shock event is treated as absence of wall or trade data.

The joint dataset is built on the complete eligible window population, including quiet windows, not only triggered shock episodes. Attach past microstructure histories to each phase using as-of joins and quality rules. Include pressure/response, replenishment/cancellation, wall distance/size, persistence, changes between 120 and 180 seconds, and missingness indicators. Never attach the nearest future snapshot.

## Learned probability model

Freeze the original M2/M3 direction models where their training/selection cutoffs precede the evaluation rows. Otherwise create past-only fitted predictions. Refit aligned trade and wall experts using the common contract label rather than reusing event-recovery probabilities.

Let qT_s and qW_s be trade and wall expert probability vectors for phase s, and r_s be causal Path outputs. Fit shallow event-bootstrap trees directly on probability inputs, without requiring logit fusion:

    pi_120 = C_120(F_120(p2, qT_120, qW_120, r_120, context_120))
    pi_180 = C_180(F_180(p2, p3, qT_120, qT_180,
                        qW_120, qW_180, r_180, phase_changes, context_180))

pi=(P_UP,P_DOWN,P_FLAT), sums to one. For a multiclass tree leaf, use training-count shrinkage toward the training prior; average tree distributions. Hyperparameters and any calibration choice are selected without looking at the final test set. Do not multiply expert probabilities as if they were independent. Trees learn conditional interactions, e.g. whether M3's bullish evidence is reliable when sell-side replenishment persists and aggressive buying stops moving price.

Train separate phase heads: M3 output can never be a phase-120 feature. Missing required phase data produces an unavailable prediction, or an explicitly separately evaluated fallback; it must not silently change the full model's input semantics.

## Entry policy

Use the existing Core payoff contract, and verify it matches the user's actual product before making actionable conclusions. With unit stake, +0.8 win, -1 loss/flat, and cost c:

    EV_UP   = 1.8 * P_UP   - 1 - c_UP
    EV_DOWN = 1.8 * P_DOWN - 1 - c_DOWN

At zero additional cost the break-even directional win probability is 1/1.8 = 55.56%. Do not substitute 1-P_UP for P_DOWN when flats are possible. Select the higher positive EV only when a validation-selected evidence margin and data-quality conditions pass; otherwise WAIT. Margin selection is performed on validation temporal blocks and evaluated unchanged later. This does not turn a point estimate above threshold into a guarantee.

M2 may propose an entry using only phase-120 inputs. If still unentered, M3 may propose an entry using phase-180 inputs. Once entered, hold until the contract's settlement: later model updates are diagnostic and cannot create a new opposite position or an assumed early exit. The state machine is UNENTERED -> ENTERED -> SETTLED. A configuration that outputs only the final M3 conclusion can keep M2 internal.

## Training and evidence requirements

1. Freeze sources and audit overlapping availability across the M2/M3/Path and microstructure pipelines. Report matched windows and rejection reasons rather than claiming all 2,331 shock episodes are joint samples.
2. Replay static archives for trade features and eligible direction/Path inputs only; actual wall lifecycle requires local wall facts or valid local depth replay. Keep reconstructed-history provenance visible.
3. Use chronological outer train/selection/calibration/test periods with complete-window grouping and forward-label purging. Within training, fit trade/wall experts on earlier blocks and generate later-block predictions for the stack. Never train the stack on in-sample expert predictions. Save fold identities, model hashes and every cutoff.
4. First run an identity/feature-parity audit, then train experts and phase heads. Include train/validation/test loss, AUC, Brier, calibration and independent temporal block counts. Flat-aware probability metrics are separate from binary metrics conditional on non-flat outcomes.
5. Matched-window ablations: M2/M3 alone; M2/M3+Path; add trade expert; add wall expert; add both. Compare probability metrics on identical windows and decision value at matched coverage. Report abstention, entry counts, observed payout, temporal consistency and uncertainty; no threshold hunting on test.
6. Retain every trained candidate and its raw predictions regardless of acceptance. After development, freeze one complete stack and policy for genuinely new Future OOS. No live change occurs during this redesign.

## Current project evidence

- `fixed_joint_oos.rs` freezes phases 120/180 and emits a joint prediction after both; its settlement is T0+600 with strike P(T0).
- `fixed_joint_model.rs::replay_direction` supports the frozen historical M2/M3 models and checks historical model cutoff.
- `historical_tree_fusion.rs` already accepts p2/p3 directly as tree inputs and checks temporal OOF provenance.
- `event_contract.rs` defines +0.8/-1 and treats flat as loss.
- The recent special-signal dataset has event-relative labels and only triggered episodes; it needs rebuilding for the window-level task.

References: https://scikit-learn.org/stable/modules/generated/sklearn.ensemble.StackingClassifier.html and https://scikit-learn.org/stable/modules/calibration.html document out-of-sample stacking inputs and independent calibration data. Implementation remains Rust; these references explain the statistical requirements.
