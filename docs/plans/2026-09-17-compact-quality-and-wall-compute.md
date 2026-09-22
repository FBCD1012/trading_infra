# Compact quality separation and equivalent Wall computation

Scope approved by the operator: repair compact rejection of delayed valid input and reduce redundant Wall analysis work. No production start, model change, realtime freshness relaxation, or modification of existing artifacts.

1. Add a failing regression reproducing the 1,367ms exchange-to-receive delay. Preserve valid delayed rows in their existing factual receive bucket, flag `delayed_source_rows`, and retain rejection of future/inconsistent clocks. Verify flagged compact ranges remain degraded.
2. Replace repeated neighboring-gap sorting with a bounded sliding sorted window. Compare every window against the original independently sorted calculation, including duplicates, boundaries and invalid peers. Preserve quantiles, vacuum detection, candidate cadence and lifecycle semantics.
3. Replace the extra full Wall snapshot used only for coverage with an O(1) coverage accessor. Check exact equality against the existing snapshot. Do not introduce full-level derivation caching: the current derivation context is only three scalars.
4. Separate compact SLO missing-second, late/rejected-row and publication-failure counters. Do not label archive quality as a websocket disconnect; preserve old SLO readers with additive fields and row-only dropped counts.
5. Run focused regressions, affected library/architecture tests, format/check, and release pressure tests. Record measured improvements and remaining limits; do not claim elimination of live scheduling tails from synthetic results.

Existing CSV/JSON protocols are unchanged. Quality uses the existing extensible flags field, and old artifacts remain immutable.
