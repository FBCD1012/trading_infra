# Rust port of the fixed RAW pressure pilot

Keep the existing hypothesis, phase, group definitions and matching calipers unchanged. Implement an offline `trading-research` binary using shared CSV/JSON storage and existing RAW point contracts, with no extra dependencies. Preserve the Python pilot as a parity reference, not as the execution dependency.

Test first: classification and future isolation, long/short path outcomes and exact frozen-dataset parity. Verify matched window IDs, counts, outcomes and floating-point results within numerical tolerance. New result directory only; no retraining, live collectors, runtime binary replacement, cleanup, commit or push.

Statistical caveats carry over: temporal test has been used previously, sample is sparse, legacy provenance remains uncertain, prices are sampled not executable, no order-book attribution or costs. Do not convert descriptive differences into alpha claims.
