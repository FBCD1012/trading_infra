# Causal walk-forward joint research design

Approved direction: reuse official Binance archive ingestion and the existing Rust event-time reconstruction. Do not promote a model, restart live services, or treat archive event-time as verified online availability.

Three approaches considered:

1. Apply the latest frozen Path to older windows. Cheap, but leaks future training/selection information. Rejected.
2. Refit Path only while retaining the newest M2/M3. Still leaks on older windows before those models' cutoffs. Rejected.
3. Refit every required base on past-only folds, then train the fusion layer only on those out-of-fold base outputs. Chosen.

Data flow: official `aggTrades + 1m klines` → verified cache → event-time raw windows with T0/120/180/600 anchors and exact source hashes → blocked walk-forward folds → past-only M2/M3 and four Path quantile heads → OOF evidence with model cutoff and source identity → fusion training/selection/calibration → untouched later test. Use the same event set for M3, no-path, and path-aware comparisons. Any missing anchor, stale trade, sequence gap, flat label, or failed cutoff is a rejection, not an imputed zero.

The first implementation slice establishes a reusable raw window protocol and split gate, then proves it on cached days. Expanding to three months is a bounded batch operation with an explicit disk/network estimate and immutable artifacts. With only two cached aggTrade days, no claim of a statistically credible new joint model is permitted.
