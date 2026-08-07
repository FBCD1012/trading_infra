# Crowd Entry Identity Recovery Design

## Problem

Crowd Entry uses two timestamps for one logical signal. Contract registration and settlement use the liquidity snapshot timestamp, while the probability lifecycle freezes a formal signal using the later local processing timestamp. A restart therefore reconstructs a different `ContractId` and cannot find an already acknowledged settlement. The lifecycle remains `FormalFrozen` and refuses to release later formal signals.

The observed legacy mismatch is 78 ms:

- registered settlement: `1785764028780 -> 1785764628780`
- frozen lifecycle: `1785764028858 -> 1785764628858`

## Decision

Use the contract draft snapshot timestamp as the canonical signal identity throughout the live Crowd Entry path.

1. The runtime probability observation receives the draft's `signal_ts_ms`, not the local processing clock.
2. Formal signal, registered contract, settlement task, and restart lookup therefore produce the same signal and target timestamps.
3. Startup reconciliation supports legacy frozen states by looking up an acknowledged settlement from the persisted candidate observation identity when the direct canonical lookup misses.
4. Legacy recovery must require an exact contract ID reconstructed from the stored candidate observation; it must not use a time-range or nearest-neighbour query.
5. Once the acknowledged result is found, the existing settlement transition persists `Settled`, and the next eligible observation may start a new signal.

This changes identity plumbing and restart recovery only. It does not change liquidity health, Monte Carlo readiness, probability thresholds, the 600-second horizon, settlement pricing, or Paper/Live restrictions.

## Data Flow

`liquidity snapshot timestamp -> draft signal identity -> probability observation -> formal signal -> registered contract -> settlement ID`

On restart:

`FormalFrozen -> canonical ID lookup -> legacy exact-ID fallback -> acknowledged result -> Settled -> next eligible observation`

## Error Handling

- A malformed legacy candidate identity produces no fallback match and remains auditable; it is never matched approximately.
- Only acknowledged settlement results may release a restored formal state.
- Direct canonical lookup remains first, so newly written states do not depend on legacy parsing.
- Existing database and journal data are not deleted or rewritten.

## Tests

- Runtime identity test: different processing and snapshot timestamps still produce the snapshot-based lifecycle timestamp.
- Legacy recovery test: a frozen state with a 78 ms processing offset resolves the exact acknowledged contract ID stored in its candidate observation identity.
- Negative recovery test: malformed or unrelated candidate identities do not match a settlement.
- Existing Crowd Entry process, settlement, formatting, and full project tests remain green.
