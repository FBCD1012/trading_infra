# Snapshot Quality Reliability Design

## Problem

M2/M3 live-shadow predictions require a causal snapshot no more than two seconds old and marked both `High` confidence and execution-grade. The shared microstructure recorder emits periodic rows every five seconds, so a quiet market can leave no qualifying row near an M2/M3 boundary. Starting the terminal display also takes over the complete research runtime, which creates feed warm-up gaps. Separately, the future-OOS launcher checks an obsolete model directory and is restarted indefinitely, while settlement replaces the original candidate rejection with `missing_prediction`.

## Considered approaches

1. Increase all periodic recording from five seconds to one second. This is simple but increases the large shared research tape by about five times.
2. Increase the live-shadow maximum snapshot age. This reduces missing predictions but weakens the frozen causal data-quality contract and is rejected.
3. Add narrow boundary coverage and remove avoidable runtime restarts. This preserves the two-second contract without multiplying all research data and is the selected approach.

## Design

### Runtime attachment

The pricing display will attach to an already-running all-strategy session by default. It will start the backend only when no healthy liquidity service is available, with an explicit option to force takeover when operationally necessary. Cleanup will stop only a backend that the display itself started.

### Boundary coverage

The microstructure recorder will emit an additional `model_boundary` row once per M2/M3 observation boundary. Coverage is generated from the existing high-frequency liquidity snapshot loop during the final two seconds before minute offsets 2 and 3 of every ten-minute window. The row retains the real snapshot timestamp and existing confidence/execution-grade fields; it does not relabel stale data or admit post-boundary information.

### OOS supervision

The future-OOS launcher will use the initialized output directory's frozen models. Configuration errors discovered before the child loop will be treated as permanent startup failures rather than a five-second restart storm.

### Rejection provenance

Settlement will preserve an existing precise rejection reason such as `snapshot_not_high_quality` or `stale_snapshot`. `missing_prediction` is used only when no earlier reason exists. The CSV terminal record therefore remains historically diagnosable.

## Verification

- Rust tests prove boundary rows are emitted once, remain causal, and retain quality flags.
- Live-shadow tests prove settlement preserves the first rejection reason.
- Shell tests prove display attach/start ownership and OOS model-directory behavior.
- Run focused suites, shell syntax checks, formatting, and the complete Rust test suite.

Strategy coefficients, probability calculations, and the two-second data-quality gate remain unchanged.
