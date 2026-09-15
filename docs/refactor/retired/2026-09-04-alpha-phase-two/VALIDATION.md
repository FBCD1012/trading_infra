# Verification

- Red: new retirement test failed on `R2sStFar.is_retired()` before implementation.
- Alpha: 43 passed; retirement and exact-source SHA-256 checks: 9 passed.
- Architecture boundaries: 158 passed; governance/risk/historical reports: 20 passed.
- Runtime library: 713 passed, including default config, explicit stage registration, paper, display and lifecycle. Initial sandbox run rejected five disposable-listener tests; authorized rerun passed all 713.
- `cargo check --workspace --all-targets --all-features`: passed with three pre-existing unused-import warnings in research CLI dispatch.
- Full workspace test suite was not executed. No release binary replacement, service restart, merge or push was performed.
- Preserved pre-existing path collector and settlement-retention changes; this patch only modifies the Alpha portion of shared configuration/test files.
